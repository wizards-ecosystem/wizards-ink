use std::cmp::Ordering;

use crate::api::Session;
use crate::ast::{self, ExprId, PatId, TypeId};
use crate::check::types::{ConstId, EnumId, ModuleId, StructId};
use crate::check::world::TypeDef;
use crate::check::{ArgSource, CallTarget, NameRes, PatRes};
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::{
    Budget, COLLECTION_ELEMENT_RETIREMENT_WORK, append_owned_text, copy_owned_text, finish_owned,
    format_owned_text, retire_text, u64_len,
};
use crate::span::Span;

use super::identities::{effect_lookup, identity_key, map_get, resolve_effect, type_identity};
use super::retirement::{charge_collection_retirement_walk, push_node, push_slot, retire_role};
use super::{
    DeclarationIndex, DeclarationKind, IDENTITY_KEY_BYTES, Identity, MODULE_KEY_BYTES, Occurrence,
    Occurrences, Role, SPAN_KEY_BYTES, module_index,
};

impl Session {
    pub(super) fn semantic_occurrences(
        &self,
        budget: &dyn Budget,
    ) -> Result<Occurrences, CompilerError> {
        budget.work(1)?;
        let mut out = Occurrences::default();
        let declarations = DeclarationIndex::new(budget, &self.checked.world)?;
        let collected = (|| {
            for index in 0..self.modules.len() {
                budget.work(1)?;
                if self.modules[index].is_standard() {
                    continue;
                }
                self.collect_module_occurrences(budget, index, &declarations, &mut out)?;
            }
            Ok::<(), CompilerError>(())
        })();
        finish_owned(budget, declarations, collected, |budget, declarations| {
            declarations.retire(budget)
        })?;
        let mut key_bytes = 0u64;
        for occurrence in &out.values {
            budget.work(1)?;
            key_bytes = key_bytes
                .checked_add(occurrence_key_bytes(budget, occurrence)?)
                .ok_or_else(|| budget.overflow_error())?;
        }
        budget.sort(u64_len(budget, out.values.len())?, key_bytes)?;
        out.values.sort_by(occurrence_cmp);
        budget.work(u64_len(budget, out.values.len())?)?;
        let mut duplicates = 0usize;
        for pair in out.values.windows(2) {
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
        out.values.dedup();
        budget.poll()?;
        Ok(out)
    }

    fn collect_module_occurrences(
        &self,
        budget: &dyn Budget,
        index: usize,
        declarations: &DeclarationIndex,
        out: &mut Occurrences,
    ) -> Result<(), CompilerError> {
        let module_id = module_id(budget, index)?;
        let module = &self.modules[index].lowered.module;
        let world = &self.checked.world;
        let tables = &self.checked.module_tables[index];

        for binding in &tables.bindings {
            budget.work(1)?;
            push(
                budget,
                out,
                Identity::Binding(index, binding.decl),
                index,
                binding.decl,
                Role::Token,
                true,
            )?;
        }

        // A bound or a conformance's interface names an interface, never a
        // type, so the type walk below leaves these to `collect_interface`.
        let mut interfaces = Vec::new();
        let mut interfaces_capacity = 0;
        let collected = (|| -> Result<(), CompilerError> {
            for item in module.written_items() {
                budget.work(1)?;
                match item {
                    ast::Item::Import(import) => {
                        if let Some(binding) = import.bound_name()
                            && let Some(last) = import.path.last()
                        {
                            let identity = Identity::ImportBinding(index, binding.span);
                            let segment = copy_owned_text(budget, &last.text)?;
                            let role = if import.binding.is_some() {
                                Role::Alias {
                                    segment,
                                    path: (last.span.start, last.span.end),
                                }
                            } else {
                                Role::ImplicitImport { segment }
                            };
                            push(budget, out, identity, index, binding.span, role, true)?;
                            if let [module, _] = import.path.as_slice()
                                && let Some(target) = self.project_module(budget, &module.text)?
                            {
                                push(
                                    budget,
                                    out,
                                    Identity::Module(target),
                                    index,
                                    module.span,
                                    Role::Token,
                                    false,
                                )?;
                            }
                            if let Some(definition) =
                                self.imported_type(budget, index, &binding.text)?
                                && let Some(segment) = import.path.last()
                            {
                                push(
                                    budget,
                                    out,
                                    type_identity(definition),
                                    index,
                                    segment.span,
                                    Role::Token,
                                    false,
                                )?;
                            } else if let Some(target) =
                                map_get(budget, &world.module(module_id).imports, &binding.text)?
                                && let Some(target) =
                                    module_index(budget, self.modules.len(), *target)?
                                && let Some(segment) = import.path.last()
                            {
                                push(
                                    budget,
                                    out,
                                    Identity::Module(target),
                                    index,
                                    segment.span,
                                    Role::Token,
                                    false,
                                )?;
                            } else if let Some(identity) =
                                self.imported_interface(budget, import)?
                                && let Some(segment) = import.path.last()
                            {
                                push(
                                    budget,
                                    out,
                                    identity,
                                    index,
                                    segment.span,
                                    Role::Token,
                                    false,
                                )?;
                            }
                        }
                    }
                    ast::Item::Struct(def) => {
                        if let Some(id) = declarations.get(
                            budget,
                            DeclarationKind::Struct,
                            module_id,
                            def.name.span,
                        )? {
                            let id = StructId(id);
                            push(
                                budget,
                                out,
                                Identity::Struct(id),
                                index,
                                def.name.span,
                                Role::Token,
                                true,
                            )?;
                            for (field, declared) in def.fields.iter().enumerate() {
                                budget.work(1)?;
                                let field =
                                    u32::try_from(field).map_err(|_| budget.overflow_error())?;
                                push(
                                    budget,
                                    out,
                                    Identity::Field(id, field),
                                    index,
                                    declared.name.span,
                                    Role::Token,
                                    true,
                                )?;
                            }
                        }
                        self.collect_generic_declarations(budget, index, &def.generics, out)?;
                        self.collect_bounds(
                            budget,
                            index,
                            &def.generics,
                            out,
                            (&mut interfaces, &mut interfaces_capacity),
                        )?;
                    }
                    ast::Item::Enum(def) => {
                        if let Some(id) = declarations.get(
                            budget,
                            DeclarationKind::Enum,
                            module_id,
                            def.name.span,
                        )? {
                            let id = EnumId(id);
                            push(
                                budget,
                                out,
                                Identity::Enum(id),
                                index,
                                def.name.span,
                                Role::Token,
                                true,
                            )?;
                            for (variant, declared) in def.variants.iter().enumerate() {
                                budget.work(1)?;
                                let variant =
                                    u32::try_from(variant).map_err(|_| budget.overflow_error())?;
                                push(
                                    budget,
                                    out,
                                    Identity::Variant(id, variant),
                                    index,
                                    declared.name.span,
                                    Role::Token,
                                    true,
                                )?;
                                for (field, label) in declared.labels.iter().enumerate() {
                                    budget.work(1)?;
                                    let field = u32::try_from(field)
                                        .map_err(|_| budget.overflow_error())?;
                                    push(
                                        budget,
                                        out,
                                        Identity::VariantField(id, variant, field),
                                        index,
                                        label.span,
                                        Role::Token,
                                        true,
                                    )?;
                                }
                            }
                        }
                        self.collect_generic_declarations(budget, index, &def.generics, out)?;
                        self.collect_bounds(
                            budget,
                            index,
                            &def.generics,
                            out,
                            (&mut interfaces, &mut interfaces_capacity),
                        )?;
                    }
                    ast::Item::Fn(def) => {
                        budget.lookup(8)?;
                        let id = world.fn_id(module_id, def.site);
                        push(
                            budget,
                            out,
                            self.function_identity(budget, id)?,
                            index,
                            def.name.span,
                            Role::Token,
                            true,
                        )?;
                        self.collect_generic_declarations(budget, index, &def.generics, out)?;
                        self.collect_bounds(
                            budget,
                            index,
                            &def.generics,
                            out,
                            (&mut interfaces, &mut interfaces_capacity),
                        )?;
                        if let Some(uses) = &def.uses {
                            self.collect_uses(budget, index, uses, out)?;
                        }
                    }
                    ast::Item::Const(def) => {
                        if let Some(id) = declarations.get(
                            budget,
                            DeclarationKind::Constant,
                            module_id,
                            def.name.span,
                        )? {
                            let id = ConstId(id);
                            push(
                                budget,
                                out,
                                Identity::Constant(id),
                                index,
                                def.name.span,
                                Role::Token,
                                true,
                            )?;
                        }
                    }
                    ast::Item::Effect(def) => {
                        self.collect_effect_paths(budget, index, &def.path, true, out)?;
                    }
                    ast::Item::Test(_) => {}
                    ast::Item::Interface(def) => {
                        if !def.name.text.is_empty() {
                            push(
                                budget,
                                out,
                                Identity::Interface(index, def.name.span),
                                index,
                                def.name.span,
                                Role::Token,
                                true,
                            )?;
                        }
                        self.collect_generic_declarations(budget, index, &def.generics, out)?;
                        self.collect_bounds(
                            budget,
                            index,
                            &def.generics,
                            out,
                            (&mut interfaces, &mut interfaces_capacity),
                        )?;
                        let declared = self.declared_interface(budget, module_id, def)?;
                        for requirement in &def.requirements {
                            budget.work(1)?;
                            if let Some(interface) = declared {
                                let info = world.interface_info(interface);
                                let mut found = None;
                                for (position, registered) in info.requirements.iter().enumerate() {
                                    budget.work(1)?;
                                    if registered.span == requirement.span {
                                        found = Some(position);
                                        break;
                                    }
                                }
                                if let Some(position) = found {
                                    push(
                                        budget,
                                        out,
                                        Identity::Requirement(
                                            interface,
                                            u32::try_from(position)
                                                .map_err(|_| budget.overflow_error())?,
                                        ),
                                        index,
                                        requirement.name.span,
                                        Role::Token,
                                        true,
                                    )?;
                                }
                            }
                            self.collect_generic_declarations(
                                budget,
                                index,
                                &requirement.generics,
                                out,
                            )?;
                            self.collect_bounds(
                                budget,
                                index,
                                &requirement.generics,
                                out,
                                (&mut interfaces, &mut interfaces_capacity),
                            )?;
                            if let Some(uses) = &requirement.uses {
                                self.collect_uses(budget, index, uses, out)?;
                            }
                        }
                    }
                    ast::Item::Conform(def) => {
                        self.collect_type_path(budget, index, &def.target, out)?;
                        self.collect_generic_declarations(budget, index, &def.generics, out)?;
                        self.collect_bounds(
                            budget,
                            index,
                            &def.generics,
                            out,
                            (&mut interfaces, &mut interfaces_capacity),
                        )?;
                        push_slot(
                            budget,
                            &mut interfaces,
                            &mut interfaces_capacity,
                            def.interface,
                        )?;
                        self.collect_interface(budget, index, def.interface, out)?;
                    }
                }
            }

            if interfaces.len() > 1 {
                budget.sort(
                    u64_len(budget, interfaces.len())?,
                    u64_len(budget, interfaces.len())?
                        .checked_mul(4)
                        .ok_or_else(|| budget.overflow_error())?,
                )?;
                interfaces.sort_unstable_by_key(|id| id.0);
            }
            // A derived codec is generated from its declaration, so it has no
            // reference of its own to rename.
            let mut next = 0;
            for ty in 0..module.types.len() {
                budget.work(1)?;
                let ty = TypeId(u32::try_from(ty).map_err(|_| budget.overflow_error())?);
                if interfaces.get(next) == Some(&ty) {
                    next += 1;
                    continue;
                }
                if module.is_derived_span(module.ty(ty).span) {
                    continue;
                }
                self.collect_type(budget, index, ty, out)?;
            }
            for pat in 0..module.pats.len() {
                budget.work(1)?;
                let pat = PatId(u32::try_from(pat).map_err(|_| budget.overflow_error())?);
                if module.is_derived_span(module.pat(pat).span) {
                    continue;
                }
                self.collect_pattern(budget, index, pat, out)?;
            }
            for expr in 0..module.exprs.len() {
                budget.work(1)?;
                let expr = ExprId(u32::try_from(expr).map_err(|_| budget.overflow_error())?);
                if module.is_derived_span(module.expr(expr).span) {
                    continue;
                }
                self.collect_expr(budget, index, expr, out)?;
            }
            budget.poll()
        })();
        finish_owned(budget, interfaces, collected, |budget, interfaces| {
            charge_collection_retirement_walk(budget, interfaces_capacity, interfaces.len())
        })
    }

    fn collect_generic_declarations(
        &self,
        budget: &dyn Budget,
        index: usize,
        generics: &[ast::GenericParam],
        out: &mut Occurrences,
    ) -> Result<(), CompilerError> {
        for generic in generics {
            budget.work(1)?;
            push(
                budget,
                out,
                Identity::Generic(index, generic.name.span),
                index,
                generic.name.span,
                Role::Token,
                true,
            )?;
        }
        budget.poll()
    }

    fn collect_bounds(
        &self,
        budget: &dyn Budget,
        index: usize,
        generics: &[ast::GenericParam],
        out: &mut Occurrences,
        (interfaces, capacity): (&mut Vec<TypeId>, &mut u64),
    ) -> Result<(), CompilerError> {
        for generic in generics {
            for bound in &generic.bounds {
                budget.work(1)?;
                push_slot(budget, interfaces, capacity, *bound)?;
                self.collect_interface(budget, index, *bound, out)?;
            }
        }
        budget.poll()
    }

    fn collect_uses(
        &self,
        budget: &dyn Budget,
        index: usize,
        uses: &ast::UsesClause,
        out: &mut Occurrences,
    ) -> Result<(), CompilerError> {
        for effect in &uses.effects {
            budget.work(1)?;
            self.collect_effect_paths(budget, index, &effect.segments, false, out)?;
        }
        budget.poll()
    }

    fn collect_effect_paths(
        &self,
        budget: &dyn Budget,
        index: usize,
        segments: &[ast::Name],
        declaration: bool,
        out: &mut Occurrences,
    ) -> Result<(), CompilerError> {
        let module = module_id(budget, index)?;
        if !declaration
            && let Some(first) = segments.first()
            && let Some(target) = self.import_target(budget, index, &first.text)?
        {
            if let Some(identity) = self.import_identity(budget, index, &first.text)? {
                push(budget, out, identity, index, first.span, Role::Token, false)?;
            }
            let standard = target.0 < crate::check::world::STD_MODULES as u32;
            let mut relative = String::new();
            let mut relative_capacity = 0;
            let collected = (|| {
                for end in 2..=segments.len() {
                    budget.work(1)?;
                    if !relative.is_empty() {
                        append_owned_text(budget, &mut relative, &mut relative_capacity, ".")?;
                    }
                    append_owned_text(
                        budget,
                        &mut relative,
                        &mut relative_capacity,
                        &segments[end - 1].text,
                    )?;
                    let id = if standard {
                        let path = format_owned_text(
                            budget,
                            format_args!("{}.{}", self.checked.world.module(target).name, relative),
                        )?;
                        let found = effect_lookup(budget, &self.checked.world.effects, None, &path);
                        finish_owned(budget, path, found, |budget, path| {
                            retire_text(budget, path)
                        })?
                    } else {
                        effect_lookup(budget, &self.checked.world.effects, Some(target), &relative)?
                    };
                    if let Some(id) = id {
                        push(
                            budget,
                            out,
                            Identity::Effect(id),
                            index,
                            segments[end - 1].span,
                            Role::Token,
                            false,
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
                    append_owned_text(budget, &mut path, &mut path_capacity, ".")?;
                }
                append_owned_text(budget, &mut path, &mut path_capacity, &segment.text)?;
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
                        out,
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

    /// A type path, which a conformance's target is too.
    fn collect_type_path(
        &self,
        budget: &dyn Budget,
        index: usize,
        segments: &[ast::Name],
        out: &mut Occurrences,
    ) -> Result<(), CompilerError> {
        match segments {
            [name] => {
                if let Some(generic) =
                    self.generic_identity(budget, index, &name.text, name.span.start)?
                {
                    push(budget, out, generic, index, name.span, Role::Token, false)?;
                } else if let Some(identity) =
                    self.imported_type_identity(budget, index, &name.text)?
                {
                    push(budget, out, identity, index, name.span, Role::Token, false)?;
                } else if let Some(identity) =
                    self.local_type_identity(budget, index, &name.text)?
                {
                    push(budget, out, identity, index, name.span, Role::Token, false)?;
                }
            }
            [binding, name] => {
                if let Some(import) = self.import_identity(budget, index, &binding.text)? {
                    push(budget, out, import, index, binding.span, Role::Token, false)?;
                    if let Some(target) = self.import_target(budget, index, &binding.text)?
                        && let Some(identity) =
                            self.module_type_identity(budget, target, &name.text)?
                    {
                        push(budget, out, identity, index, name.span, Role::Token, false)?;
                    }
                }
            }
            _ => {}
        }
        budget.poll()
    }

    /// A bound or a conformance's interface. A derived trait is not an
    /// interface even where an interface of that name is declared, because the
    /// checker reads it as the trait.
    fn collect_interface(
        &self,
        budget: &dyn Budget,
        index: usize,
        id: TypeId,
        out: &mut Occurrences,
    ) -> Result<(), CompilerError> {
        budget.work(1)?;
        let module = &self.modules[index].lowered.module;
        let ast::TypeRefKind::Path { segments, .. } = &module.ty(id).kind else {
            return budget.poll();
        };
        match segments.as_slice() {
            [name] if crate::check::traits::Trait::parse(&name.text).is_none() => {
                if let Some(identity) = self.local_interface(budget, index, &name.text)? {
                    push(budget, out, identity, index, name.span, Role::Token, false)?;
                } else if let Some(identity) =
                    self.imported_interface_binding(budget, index, &name.text)?
                {
                    push(budget, out, identity, index, name.span, Role::Token, false)?;
                }
            }
            [binding, name] => {
                if let Some(import) = self.import_identity(budget, index, &binding.text)? {
                    push(budget, out, import, index, binding.span, Role::Token, false)?;
                    if let Some(target) = self.import_target(budget, index, &binding.text)?
                        && let Some(target) = module_index(budget, self.modules.len(), target)?
                        && let Some(identity) = self.local_interface(budget, target, &name.text)?
                    {
                        push(budget, out, identity, index, name.span, Role::Token, false)?;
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
        out: &mut Occurrences,
    ) -> Result<(), CompilerError> {
        budget.work(1)?;
        let module = &self.modules[index].lowered.module;
        let ast::TypeRefKind::Path { segments, .. } = &module.ty(id).kind else {
            if let ast::TypeRefKind::Fn {
                uses: Some(uses), ..
            } = &module.ty(id).kind
            {
                self.collect_uses(budget, index, uses, out)?;
            }
            return budget.poll();
        };
        self.collect_type_path(budget, index, segments, out)
    }

    fn collect_pattern(
        &self,
        budget: &dyn Budget,
        index: usize,
        id: PatId,
        out: &mut Occurrences,
    ) -> Result<(), CompilerError> {
        let module = &self.modules[index].lowered.module;
        let tables = &self.checked.module_tables[index];
        budget.work(1)?;
        let ast::PatKind::Path { segments, args } = &module.pat(id).kind else {
            return budget.poll();
        };
        budget.lookup(4)?;
        let Some(resolution) = tables.pat_res.get(&id) else {
            return budget.poll();
        };
        match resolution {
            PatRes::Binding(_) => {
                if let [name] = segments.as_slice()
                    && let Some(identity) =
                        self.binding_identity(budget, index, &name.text, name.span.start)?
                {
                    push(budget, out, identity, index, name.span, Role::Token, false)?;
                }
            }
            PatRes::Variant {
                enm,
                variant,
                fields,
            } => {
                let labels = self.checked.world.enum_info(*enm).variant_labels(*variant);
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
                                    Identity::VariantField(*enm, *variant, field),
                                    label.as_str(),
                                )
                            })
                        },
                        out,
                    )?;
                }
                if segments.len() == 3
                    && let Some(identity) =
                        self.import_identity(budget, index, &segments[0].text)?
                {
                    push(
                        budget,
                        out,
                        identity,
                        index,
                        segments[0].span,
                        Role::Token,
                        false,
                    )?;
                }
                if segments.len() > 1 {
                    let qualifier = &segments[segments.len() - 2];
                    let identity = if segments.len() == 2 {
                        self.imported_type_identity_for(
                            budget,
                            index,
                            &qualifier.text,
                            TypeDef::Enum(*enm),
                        )?
                        .unwrap_or(Identity::Enum(*enm))
                    } else {
                        Identity::Enum(*enm)
                    };
                    push(
                        budget,
                        out,
                        identity,
                        index,
                        qualifier.span,
                        Role::Token,
                        false,
                    )?;
                }
                if let Some(name) = segments.last() {
                    push(
                        budget,
                        out,
                        Identity::Variant(*enm, *variant),
                        index,
                        name.span,
                        Role::Token,
                        false,
                    )?;
                }
            }
            PatRes::Struct {
                id: structure,
                fields,
            } => {
                if let Some(name) = segments.last() {
                    if segments.len() == 2
                        && let Some(identity) =
                            self.import_identity(budget, index, &segments[0].text)?
                    {
                        push(
                            budget,
                            out,
                            identity,
                            index,
                            segments[0].span,
                            Role::Token,
                            false,
                        )?;
                    }
                    let identity = if segments.len() == 1 {
                        self.imported_type_identity_for(
                            budget,
                            index,
                            &name.text,
                            TypeDef::Struct(*structure),
                        )?
                        .unwrap_or(Identity::Struct(*structure))
                    } else {
                        Identity::Struct(*structure)
                    };
                    push(budget, out, identity, index, name.span, Role::Token, false)?;
                }
                if let Some(args) = args {
                    let names = &self.checked.world.struct_info(*structure).fields;
                    self.collect_pattern_fields(
                        budget,
                        index,
                        (args, fields),
                        |field| {
                            names.get(field as usize).map(|(name, _)| {
                                (Identity::Field(*structure, field), name.as_str())
                            })
                        },
                        out,
                    )?;
                }
            }
        }
        budget.poll()
    }

    fn collect_expr(
        &self,
        budget: &dyn Budget,
        index: usize,
        id: ExprId,
        out: &mut Occurrences,
    ) -> Result<(), CompilerError> {
        let module = &self.modules[index].lowered.module;
        let tables = &self.checked.module_tables[index];
        budget.work(1)?;
        let expr = module.expr(id);
        budget.lookup(4)?;
        if let Some(resolution) = tables.name_res.get(&id).copied()
            && let Some(mut identity) =
                self.name_identity(budget, index, resolution, expr.span.start)?
        {
            let span = terminal_name_span(expr).unwrap_or(expr.span);
            if let (NameRes::StructCtor(structure), ast::ExprKind::Name(name)) =
                (resolution, &expr.kind)
                && let Some(import) = self.imported_type_identity_for(
                    budget,
                    index,
                    name,
                    TypeDef::Struct(structure),
                )?
            {
                identity = import;
            }
            push(budget, out, identity, index, span, Role::Token, false)?;
            if let NameRes::Variant(enm, _) = resolution
                && let Some(span) = enum_qualifier_span(module, expr)
            {
                let identity = if enum_qualifier_is_bare(module, expr) {
                    self.imported_type_identity_for(
                        budget,
                        index,
                        span.text(&self.modules[index].source),
                        TypeDef::Enum(enm),
                    )?
                    .unwrap_or(Identity::Enum(enm))
                } else {
                    Identity::Enum(enm)
                };
                push(budget, out, identity, index, span, Role::Token, false)?;
            }
        }
        match &expr.kind {
            ast::ExprKind::Field { base, name, .. } => {
                budget.lookup(4)?;
                if let Some(field) = tables.field_res.get(&id).copied()
                    && let Some(structure) = self.receiver_struct(budget, index, *base)?
                {
                    push(
                        budget,
                        out,
                        Identity::Field(structure, field),
                        index,
                        name.span,
                        Role::Token,
                        false,
                    )?;
                }
                self.collect_import_base(budget, index, *base, out)?;
            }
            ast::ExprKind::MethodCall {
                base, name, args, ..
            } => {
                budget.lookup(4)?;
                if let Some(call) = tables.call_res.get(&id) {
                    if let Some(identity) = self.target_identity(budget, call.target)? {
                        push(budget, out, identity, index, name.span, Role::Token, false)?;
                    }
                    if let CallTarget::Variant(enm, _) = call.target
                        && let Some(span) = terminal_name_span(module.expr(*base))
                    {
                        let identity = if matches!(module.expr(*base).kind, ast::ExprKind::Name(_))
                        {
                            self.imported_type_identity_for(
                                budget,
                                index,
                                span.text(&self.modules[index].source),
                                TypeDef::Enum(enm),
                            )?
                            .unwrap_or(Identity::Enum(enm))
                        } else {
                            Identity::Enum(enm)
                        };
                        push(budget, out, identity, index, span, Role::Token, false)?;
                    }
                    self.collect_call_arguments(budget, index, call.target, &call.args, args, out)?;
                }
                budget.lookup(4)?;
                if let Some(field) = tables.field_res.get(&id).copied()
                    && let Some(structure) = self.receiver_struct(budget, index, *base)?
                {
                    push(
                        budget,
                        out,
                        Identity::Field(structure, field),
                        index,
                        name.span,
                        Role::Token,
                        false,
                    )?;
                }
                self.collect_import_base(budget, index, *base, out)?;
            }
            ast::ExprKind::Call { callee, args, .. } => {
                budget.lookup(4)?;
                if let Some(call) = tables.call_res.get(&id) {
                    let callee = module.expr(*callee);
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
                        push(budget, out, identity, index, span, Role::Token, false)?;
                    }
                    if let CallTarget::Variant(enm, _) = call.target
                        && let Some(span) = enum_qualifier_span(module, callee)
                    {
                        let identity = if enum_qualifier_is_bare(module, callee) {
                            self.imported_type_identity_for(
                                budget,
                                index,
                                span.text(&self.modules[index].source),
                                TypeDef::Enum(enm),
                            )?
                            .unwrap_or(Identity::Enum(enm))
                        } else {
                            Identity::Enum(enm)
                        };
                        push(budget, out, identity, index, span, Role::Token, false)?;
                    }
                    self.collect_call_arguments(budget, index, call.target, &call.args, args, out)?;
                }
            }
            _ => {}
        }
        budget.poll()
    }

    /// `declared` names a destructured field's identity and declared name.
    fn collect_pattern_fields<'declared>(
        &self,
        budget: &dyn Budget,
        index: usize,
        (args, fields): (&ast::PatArgs, &[(u32, PatId)]),
        declared: impl Fn(u32) -> Option<(Identity, &'declared str)>,
        out: &mut Occurrences,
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
                push(budget, out, identity, index, label.span, Role::Token, false)?;
            } else if let ast::PatKind::Path {
                segments,
                args: None,
            } = &module.pat(*pattern).kind
                && let [explicit] = segments.as_slice()
            {
                let binding = self
                    .binding_identity(budget, index, &explicit.text, explicit.span.start)?
                    .unwrap_or(Identity::Binding(index, explicit.span));
                push(
                    budget,
                    out,
                    binding,
                    index,
                    explicit.span,
                    Role::ShorthandExplicit {
                        field: copy_owned_text(budget, field_name)?,
                    },
                    false,
                )?;
                push(
                    budget,
                    out,
                    identity,
                    index,
                    explicit.span,
                    Role::ShorthandField {
                        explicit: copy_owned_text(budget, &explicit.text)?,
                    },
                    false,
                )?;
            }
        }
        budget.poll()
    }

    fn collect_import_base(
        &self,
        budget: &dyn Budget,
        index: usize,
        base: ExprId,
        out: &mut Occurrences,
    ) -> Result<(), CompilerError> {
        let module = &self.modules[index].lowered.module;
        budget.work(1)?;
        let ast::ExprKind::Name(name) = &module.expr(base).kind else {
            return budget.poll();
        };
        budget.lookup(4)?;
        if self.checked.module_tables[index]
            .name_res
            .contains_key(&base)
        {
            return budget.poll();
        }
        if let Some(identity) = self.import_identity(budget, index, name)? {
            push(
                budget,
                out,
                identity,
                index,
                module.expr(base).span,
                Role::Token,
                false,
            )?;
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
        out: &mut Occurrences,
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
                        push(budget, out, identity, index, label.span, Role::Token, false)?;
                    }
                }
                CallTarget::StructCtor(_)
                | CallTarget::StructUpdate(_)
                | CallTarget::Variant(_, _) => {
                    let field = u32::try_from(parameter).map_err(|_| budget.overflow_error())?;
                    let world = &self.checked.world;
                    let (field_identity, field_name) = match target {
                        CallTarget::StructCtor(structure) | CallTarget::StructUpdate(structure) => {
                            budget.work(1)?;
                            let Some((name, _)) =
                                world.struct_info(structure).fields.get(field as usize)
                            else {
                                return Err(budget.stop_error(CompilerError::Invalidated));
                            };
                            (Identity::Field(structure, field), name.as_str())
                        }
                        CallTarget::Variant(enm, variant) => {
                            let Some(label) = world
                                .enum_info(enm)
                                .variant_labels(variant)
                                .get(field as usize)
                            else {
                                continue;
                            };
                            (Identity::VariantField(enm, variant, field), label.as_str())
                        }
                        _ => unreachable!("matched a constructor"),
                    };
                    if let Some(label) = &argument.label {
                        push(
                            budget,
                            out,
                            field_identity,
                            index,
                            label.span,
                            Role::Token,
                            false,
                        )?;
                    } else if let ast::ExprKind::Name(explicit) =
                        &self.modules[index].lowered.module.expr(argument.value).kind
                    {
                        let span = self.modules[index].lowered.module.expr(argument.value).span;
                        budget.lookup(4)?;
                        if let Some(resolution) = self.checked.module_tables[index]
                            .name_res
                            .get(&argument.value)
                            .copied()
                            && let Some(identity) =
                                self.name_identity(budget, index, resolution, span.start)?
                        {
                            push(
                                budget,
                                out,
                                identity,
                                index,
                                span,
                                Role::ShorthandExplicit {
                                    field: copy_owned_text(budget, field_name)?,
                                },
                                false,
                            )?;
                            push(
                                budget,
                                out,
                                field_identity,
                                index,
                                span,
                                Role::ShorthandField {
                                    explicit: copy_owned_text(budget, explicit)?,
                                },
                                false,
                            )?;
                        }
                    }
                }
                CallTarget::Builtin(_) | CallTarget::Value | CallTarget::Requirement { .. } => {}
            }
        }
        budget.poll()
    }
}

/// Keeps the narrowest enclosing scope first and the one around it second.
pub(super) fn nest<'scopes>(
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

pub(super) fn push(
    budget: &dyn Budget,
    out: &mut Occurrences,
    identity: Identity,
    module: usize,
    span: Span,
    role: Role,
    declaration: bool,
) -> Result<(), CompilerError> {
    push_node(
        budget,
        &mut out.values,
        &mut out.capacity,
        Occurrence {
            identity,
            module,
            span,
            role,
            declaration,
        },
    )
}

pub(super) fn module_id(budget: &dyn Budget, index: usize) -> Result<ModuleId, CompilerError> {
    let index = index
        .checked_add(crate::check::world::STD_MODULES)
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

fn terminal_name_span(expr: &ast::Expr) -> Option<Span> {
    match &expr.kind {
        ast::ExprKind::Name(_) => Some(expr.span),
        ast::ExprKind::Field { name, .. } | ast::ExprKind::MethodCall { name, .. } => {
            Some(name.span)
        }
        _ => None,
    }
}

fn enum_qualifier_span(module: &ast::Module, expr: &ast::Expr) -> Option<Span> {
    let base = match &expr.kind {
        ast::ExprKind::Field { base, .. } | ast::ExprKind::MethodCall { base, .. } => *base,
        _ => return None,
    };
    terminal_name_span(module.expr(base))
}

fn enum_qualifier_is_bare(module: &ast::Module, expr: &ast::Expr) -> bool {
    let base = match &expr.kind {
        ast::ExprKind::Field { base, .. } | ast::ExprKind::MethodCall { base, .. } => *base,
        _ => return false,
    };
    matches!(module.expr(base).kind, ast::ExprKind::Name(_))
}
