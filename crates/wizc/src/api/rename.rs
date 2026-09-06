use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde::Serialize;

use super::Session;
use crate::ast::{self, ExprId, PatId, TypeId};
use crate::check::effects::EffectId;
use crate::check::types::{ConstId, EnumId, FnId, ModuleId, StructId, Ty};
use crate::check::world::TypeDef;
use crate::check::{ArgSource, CallTarget, NameRes, PatRes};
use crate::compiler_control::{CompilerError, CompilerProfile, CompilerRequest};
use crate::db::{AnalysisPurpose, AnalysisRole};
use crate::diagnostics::{Severity, TextEdit};
use crate::naming::{NameClass, canonicalize, is_canonical};
use crate::project;
use crate::span::Span;

#[derive(Clone, Debug, Serialize)]
pub struct WorkspaceEdits {
    pub file: String,
    pub revision: u64,
    pub edits: Vec<TextEdit>,
}

#[derive(Clone, Debug, Serialize)]
pub struct FileRename {
    pub old_file: String,
    pub new_file: String,
    pub revision: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct WorkspaceChange {
    pub edits: Vec<WorkspaceEdits>,
    pub renames: Vec<FileRename>,
}

#[derive(Clone, Debug, Serialize)]
pub struct RenameFailure {
    pub code: &'static str,
    pub message: String,
}

impl std::fmt::Display for RenameFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for RenameFailure {}

#[derive(Clone, Debug)]
pub enum RenameError {
    Rejected(RenameFailure),
    Compiler(CompilerError),
}

impl From<CompilerError> for RenameError {
    fn from(error: CompilerError) -> Self {
        Self::Compiler(error)
    }
}

impl std::fmt::Display for RenameError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Rejected(error) => error.fmt(formatter),
            Self::Compiler(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for RenameError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Rejected(error) => Some(error),
            Self::Compiler(error) => Some(error),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Identity {
    Module(usize),
    ImportBinding(usize, Span),
    Function(FnId),
    Constant(ConstId),
    Struct(StructId),
    Enum(EnumId),
    Variant(EnumId, u32),
    Field(StructId, u32),
    Generic(usize, Span),
    Binding(usize, Span),
    Effect(EffectId),
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
enum Role {
    Token,
    ShorthandExplicit { field: String },
    ShorthandField { explicit: String },
}

#[derive(Clone, Debug)]
struct Occurrence {
    identity: Identity,
    module: usize,
    span: Span,
    role: Role,
    declaration: bool,
}

impl Session {
    pub fn rename(
        &self,
        file: &str,
        offset: u32,
        new_name: &str,
    ) -> Result<WorkspaceChange, RenameError> {
        let request = CompilerRequest::new(CompilerProfile::default());
        let change = self.rename_with_request(&request, file, offset, new_name)?;
        request.try_publish()?;
        Ok(change)
    }

    pub fn rename_with_request(
        &self,
        request: &CompilerRequest,
        file: &str,
        offset: u32,
        new_name: &str,
    ) -> Result<WorkspaceChange, RenameError> {
        request.poll()?;
        self.require_complete_project()?;
        let index = self
            .index_of(file)
            .ok_or_else(|| failure("unknown-file", file))?;
        let occurrences = self.semantic_occurrences();
        let identity = target_at(&occurrences, index, offset)
            .or_else(|| (offset == 0).then_some(Identity::Module(index)))
            .ok_or_else(|| {
                failure(
                    "not-renamable",
                    "there is no renamable name at that position",
                )
            })?;
        self.build_change(
            request,
            &self.speculation_role(index, offset, new_name),
            &occurrences,
            HashMap::from([(identity, new_name.to_string())]),
        )
    }

    pub fn canonical_name_change(&self) -> Result<WorkspaceChange, RenameError> {
        let request = CompilerRequest::new(CompilerProfile::default());
        let change = self.canonical_name_change_with_request(&request)?;
        request.try_publish()?;
        Ok(change)
    }

    pub fn canonical_name_change_with_request(
        &self,
        request: &CompilerRequest,
    ) -> Result<WorkspaceChange, RenameError> {
        request.poll()?;
        self.require_complete_project()?;
        let occurrences = self.semantic_occurrences();
        let mut changes = HashMap::new();
        for occurrence in occurrences
            .iter()
            .filter(|occurrence| occurrence.declaration)
        {
            if changes.contains_key(&occurrence.identity) {
                continue;
            }
            let Some((name, class)) = self.identity_name(occurrence.identity) else {
                continue;
            };
            if !is_canonical(&name, class)
                && let Some(canonical) = canonicalize(&name, class)
            {
                changes.insert(occurrence.identity, canonical);
            }
        }
        for (index, module) in self.modules.iter().enumerate() {
            if module.is_prelude() {
                continue;
            }
            let Some(stem) = Path::new(&module.path).file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            if !is_canonical(stem, NameClass::Snake)
                && let Some(canonical) = canonicalize(stem, NameClass::Snake)
            {
                changes.insert(Identity::Module(index), canonical);
            }
        }
        if changes.is_empty() {
            return Ok(WorkspaceChange {
                edits: Vec::new(),
                renames: Vec::new(),
            });
        }
        let role = AnalysisRole {
            root: self.role.root.clone(),
            purpose: AnalysisPurpose::Speculation {
                selection: "canonical-name-change".into(),
            },
        };
        self.build_change(request, &role, &occurrences, changes)
    }

    fn require_complete_project(&self) -> Result<(), RenameError> {
        if self.complete_project {
            Ok(())
        } else {
            Err(failure(
                "incomplete-project",
                "semantic rename needs the complete project, including files that may contain reverse uses",
            ))
        }
    }

    fn build_change(
        &self,
        request: &CompilerRequest,
        role: &AnalysisRole,
        occurrences: &[Occurrence],
        changes: HashMap<Identity, String>,
    ) -> Result<WorkspaceChange, RenameError> {
        for (identity, new_name) in &changes {
            let (_, class) = self.identity_name(*identity).ok_or_else(|| {
                failure(
                    "not-renamable",
                    "the selected name has no writable declaration",
                )
            })?;
            if !is_canonical(new_name, class) || crate::syntax::token::keyword(new_name).is_some() {
                return Err(failure(
                    "invalid-rename",
                    &format!(
                        "`{new_name}` is not a canonical, unreserved name for this declaration"
                    ),
                ));
            }
        }

        let mut selected: BTreeMap<(usize, u32, u32), Vec<&Occurrence>> = BTreeMap::new();
        for occurrence in occurrences {
            if changes.contains_key(&occurrence.identity) {
                selected
                    .entry((
                        occurrence.module,
                        occurrence.span.start,
                        occurrence.span.end,
                    ))
                    .or_default()
                    .push(occurrence);
            }
        }

        let mut by_module: BTreeMap<usize, Vec<TextEdit>> = BTreeMap::new();
        for ((module, start, end), occurrences) in selected {
            let has_shorthand = occurrences
                .iter()
                .any(|occurrence| occurrence.role != Role::Token);
            let mut replacements = HashSet::new();
            let renamed_explicit = occurrences.iter().find_map(|occurrence| {
                let Role::ShorthandExplicit { .. } = &occurrence.role else {
                    return None;
                };
                Some(changes[&occurrence.identity].as_str())
            });
            let renamed_field = occurrences.iter().find_map(|occurrence| {
                let Role::ShorthandField { .. } = &occurrence.role else {
                    return None;
                };
                Some(changes[&occurrence.identity].as_str())
            });
            if let (Some(explicit), Some(field)) = (renamed_explicit, renamed_field) {
                replacements.insert(format!("{field}: {explicit}"));
            }
            for occurrence in occurrences {
                if has_shorthand && occurrence.role == Role::Token {
                    continue;
                }
                if renamed_explicit.is_some() && renamed_field.is_some() {
                    continue;
                }
                let new_name = &changes[&occurrence.identity];
                let replacement = match &occurrence.role {
                    Role::Token => new_name.clone(),
                    Role::ShorthandExplicit { field } => format!("{field}: {new_name}"),
                    Role::ShorthandField { explicit } => format!("{new_name}: {explicit}"),
                };
                replacements.insert(replacement);
            }
            if replacements.len() != 1 {
                return Err(failure(
                    "overlapping-renames",
                    "two semantic renames require different text at the same token",
                ));
            }
            by_module.entry(module).or_default().push(TextEdit {
                span: Span::new(start, end),
                replacement: replacements.into_iter().next().unwrap_or_default(),
            });
        }

        let mut renames = Vec::new();
        for (identity, new_name) in &changes {
            let Identity::Module(index) = identity else {
                continue;
            };
            let old = PathBuf::from(&self.modules[*index].path);
            let mut new = old.clone();
            new.set_file_name(format!("{new_name}.wzi"));
            if new == old {
                continue;
            }
            if self
                .modules
                .iter()
                .enumerate()
                .any(|(other, module)| other != *index && same_path(Path::new(&module.path), &new))
                || new.exists() && !same_path(&old, &new)
            {
                return Err(failure(
                    "rename-destination-exists",
                    &format!(
                        "cannot rename {} to {} because the destination exists",
                        old.display(),
                        new.display()
                    ),
                ));
            }
            renames.push(FileRename {
                old_file: self.modules[*index].path.clone(),
                new_file: new.display().to_string(),
                revision: self.revisions[*index],
            });
        }

        self.validate_virtual(request, role, &by_module, &renames, &changes)?;

        let edits = by_module
            .into_iter()
            .map(|(module, mut edits)| {
                edits.sort_by_key(|edit| (edit.span.start, edit.span.end));
                WorkspaceEdits {
                    file: self.modules[module].path.clone(),
                    revision: self.revisions[module],
                    edits,
                }
            })
            .collect();
        renames.sort_by(|left, right| left.old_file.cmp(&right.old_file));
        Ok(WorkspaceChange { edits, renames })
    }

    fn validate_virtual(
        &self,
        request: &CompilerRequest,
        role: &AnalysisRole,
        edits: &BTreeMap<usize, Vec<TextEdit>>,
        renames: &[FileRename],
        changes: &HashMap<Identity, String>,
    ) -> Result<(), RenameError> {
        let db = crate::RootDatabase::default();
        let mut modules = Vec::with_capacity(self.modules.len());
        for (index, module) in self.modules.iter().enumerate() {
            let source = match edits.get(&index) {
                Some(edits) => crate::diagnostics::apply(&module.source, edits)
                    .ok_or_else(|| failure("overlapping-renames", "the workspace edits overlap"))?,
                None => module.source.clone(),
            };
            let mut name = module.name.clone();
            if let Some(new_name) = changes.get(&Identity::Module(index)) {
                name = new_name.clone();
            }
            let path = renames
                .iter()
                .find(|rename| same_path(Path::new(&rename.old_file), Path::new(&module.path)))
                .map(|rename| rename.new_file.as_str())
                .unwrap_or(&module.path);
            modules.push(project::reanalyze_source(
                request, &db, role, module, &name, path, source,
            )?);
        }
        let entry = virtual_project_entry(&modules).unwrap_or(self.entry);
        let checked = project::check_modules_in(request, &db, role, &modules, entry)?;
        let before = error_counts(&self.checked);
        let after = error_counts(&checked);
        for (code, count) in after {
            if count > before.get(code).copied().unwrap_or(0) {
                let detail = checked
                    .module_tables
                    .iter()
                    .enumerate()
                    .flat_map(|(index, tables)| {
                        tables
                            .diagnostics
                            .iter()
                            .map(move |diagnostic| (index, diagnostic))
                    })
                    .find(|(_, diagnostic)| diagnostic.code == code)
                    .map(|(index, diagnostic)| {
                        format!(
                            "{} at byte {} `{}`",
                            diagnostic.message,
                            diagnostic.span.start,
                            diagnostic.span.text(&modules[index].source)
                        )
                    })
                    .unwrap_or_else(|| {
                        "the renamed program no longer resolves the same way".to_string()
                    });
                return Err(failure(
                    "rename-collision",
                    &format!(
                        "the rename would introduce `{code}` ({detail}); the project was left unchanged"
                    ),
                ));
            }
        }
        if !same_semantics(&self.checked, &checked) {
            return Err(failure(
                "rename-collision",
                "the rename would change what an existing reference means; the project was left unchanged",
            ));
        }
        Ok(())
    }

    fn semantic_occurrences(&self) -> Vec<Occurrence> {
        let mut out = Vec::new();
        for index in 0..self.modules.len() {
            if self.modules[index].is_prelude() {
                continue;
            }
            self.collect_module_occurrences(index, &mut out);
        }
        let mut seen = HashSet::new();
        out.retain(|occurrence| {
            seen.insert((
                occurrence.identity,
                occurrence.module,
                occurrence.span,
                occurrence.role.clone(),
                occurrence.declaration,
            ))
        });
        out
    }

    fn collect_module_occurrences(&self, index: usize, out: &mut Vec<Occurrence>) {
        let module_id = module_id(index);
        let module = &self.modules[index].lowered.module;
        let world = &self.checked.world;
        let tables = &self.checked.module_tables[index];

        for binding in &tables.bindings {
            push(
                out,
                Identity::Binding(index, binding.decl),
                index,
                binding.decl,
                Role::Token,
                true,
            );
        }

        for item in &module.items {
            match item {
                ast::Item::Import(import) => {
                    if let Some(binding) = &import.binding {
                        let identity = Identity::ImportBinding(index, binding.span);
                        push(out, identity, index, binding.span, Role::Token, true);
                        if let Some(definition) = self.imported_type(index, &binding.text)
                            && let Some(segment) = import.path.last()
                        {
                            push(
                                out,
                                type_identity(definition),
                                index,
                                segment.span,
                                Role::Token,
                                false,
                            );
                        } else if let Some(target) =
                            world.module(module_id).imports.get(&binding.text)
                            && let Some(target) = self.module_index(*target)
                            && let Some(segment) = import.path.last()
                        {
                            push(
                                out,
                                Identity::Module(target),
                                index,
                                segment.span,
                                Role::Token,
                                false,
                            );
                        }
                    }
                }
                ast::Item::Struct(def) => {
                    if let Some(id) = self.struct_id(module_id, def.name.span) {
                        push(
                            out,
                            Identity::Struct(id),
                            index,
                            def.name.span,
                            Role::Token,
                            true,
                        );
                        for (field, declared) in def.fields.iter().enumerate() {
                            push(
                                out,
                                Identity::Field(id, field as u32),
                                index,
                                declared.name.span,
                                Role::Token,
                                true,
                            );
                        }
                    }
                    self.collect_generic_declarations(index, def.span, &def.generics, out);
                }
                ast::Item::Enum(def) => {
                    if let Some(id) = self.enum_id(module_id, def.name.span) {
                        push(
                            out,
                            Identity::Enum(id),
                            index,
                            def.name.span,
                            Role::Token,
                            true,
                        );
                        for (variant, declared) in def.variants.iter().enumerate() {
                            push(
                                out,
                                Identity::Variant(id, variant as u32),
                                index,
                                declared.name.span,
                                Role::Token,
                                true,
                            );
                        }
                    }
                    self.collect_generic_declarations(index, def.span, &def.generics, out);
                }
                ast::Item::Fn(def) => {
                    let id = world.fn_id(module_id, def.site);
                    push(
                        out,
                        Identity::Function(id),
                        index,
                        def.name.span,
                        Role::Token,
                        true,
                    );
                    self.collect_generic_declarations(index, def.span, &def.generics, out);
                    if let Some(uses) = &def.uses {
                        self.collect_uses(index, uses, out);
                    }
                }
                ast::Item::Const(def) => {
                    if let Some(id) = self.const_id(module_id, def.name.span) {
                        push(
                            out,
                            Identity::Constant(id),
                            index,
                            def.name.span,
                            Role::Token,
                            true,
                        );
                    }
                }
                ast::Item::Effect(def) => {
                    self.collect_effect_paths(index, &def.path, true, out);
                }
                ast::Item::Test(_) => {}
            }
        }

        for ty in 0..module.types.len() {
            self.collect_type(index, TypeId(ty as u32), out);
        }
        for pat in 0..module.pats.len() {
            self.collect_pattern(index, PatId(pat as u32), out);
        }
        for expr in 0..module.exprs.len() {
            self.collect_expr(index, ExprId(expr as u32), out);
        }
    }

    fn collect_generic_declarations(
        &self,
        index: usize,
        _owner: Span,
        generics: &[ast::GenericParam],
        out: &mut Vec<Occurrence>,
    ) {
        for generic in generics {
            push(
                out,
                Identity::Generic(index, generic.name.span),
                index,
                generic.name.span,
                Role::Token,
                true,
            );
        }
    }

    fn collect_type(&self, index: usize, id: TypeId, out: &mut Vec<Occurrence>) {
        let module = &self.modules[index].lowered.module;
        let ast::TypeRefKind::Path { segments, .. } = &module.ty(id).kind else {
            if let ast::TypeRefKind::Fn {
                uses: Some(uses), ..
            } = &module.ty(id).kind
            {
                self.collect_uses(index, uses, out);
            }
            return;
        };
        match segments.as_slice() {
            [name] => {
                if let Some(generic) = self.generic_identity(index, &name.text, name.span.start) {
                    push(out, generic, index, name.span, Role::Token, false);
                } else if let Some(identity) = self.imported_type_identity(index, &name.text) {
                    push(out, identity, index, name.span, Role::Token, false);
                } else if let Some(identity) = self.local_type_identity(index, &name.text) {
                    push(out, identity, index, name.span, Role::Token, false);
                }
            }
            [binding, name] => {
                if let Some(import) = self.import_identity(index, &binding.text) {
                    push(out, import, index, binding.span, Role::Token, false);
                    if let Some(target) = self.import_target(index, &binding.text)
                        && let Some(identity) = self.module_type_identity(target, &name.text)
                    {
                        push(out, identity, index, name.span, Role::Token, false);
                    }
                }
            }
            _ => {}
        }
    }

    fn collect_pattern(&self, index: usize, id: PatId, out: &mut Vec<Occurrence>) {
        let module = &self.modules[index].lowered.module;
        let tables = &self.checked.module_tables[index];
        let ast::PatKind::Path { segments, args } = &module.pat(id).kind else {
            return;
        };
        let Some(resolution) = tables.pat_res.get(&id) else {
            return;
        };
        match resolution {
            PatRes::Binding(_) => {
                if let [name] = segments.as_slice()
                    && let Some(identity) =
                        self.binding_identity(index, &name.text, name.span.start)
                {
                    push(out, identity, index, name.span, Role::Token, false);
                }
            }
            PatRes::Variant { enm, variant } => {
                if segments.len() == 3
                    && let Some(identity) = self.import_identity(index, &segments[0].text)
                {
                    push(out, identity, index, segments[0].span, Role::Token, false);
                }
                if segments.len() > 1 {
                    let qualifier = &segments[segments.len() - 2];
                    let identity = if segments.len() == 2 {
                        self.imported_type_identity_for(index, &qualifier.text, TypeDef::Enum(*enm))
                            .unwrap_or(Identity::Enum(*enm))
                    } else {
                        Identity::Enum(*enm)
                    };
                    push(out, identity, index, qualifier.span, Role::Token, false);
                }
                if let Some(name) = segments.last() {
                    push(
                        out,
                        Identity::Variant(*enm, *variant),
                        index,
                        name.span,
                        Role::Token,
                        false,
                    );
                }
            }
            PatRes::Struct {
                id: structure,
                fields,
            } => {
                if let Some(name) = segments.last() {
                    if segments.len() == 2
                        && let Some(identity) = self.import_identity(index, &segments[0].text)
                    {
                        push(out, identity, index, segments[0].span, Role::Token, false);
                    }
                    let identity = if segments.len() == 1 {
                        self.imported_type_identity_for(
                            index,
                            &name.text,
                            TypeDef::Struct(*structure),
                        )
                        .unwrap_or(Identity::Struct(*structure))
                    } else {
                        Identity::Struct(*structure)
                    };
                    push(out, identity, index, name.span, Role::Token, false);
                }
                let Some(args) = args else { return };
                for (field, pattern) in fields {
                    let Some(argument) = args.args.iter().find(|argument| argument.pat == *pattern)
                    else {
                        continue;
                    };
                    let field_name = self.checked.world.struct_info(*structure).fields
                        [*field as usize]
                        .0
                        .clone();
                    if let Some(label) = &argument.label {
                        push(
                            out,
                            Identity::Field(*structure, *field),
                            index,
                            label.span,
                            Role::Token,
                            false,
                        );
                    } else if let ast::PatKind::Path {
                        segments,
                        args: None,
                    } = &module.pat(*pattern).kind
                        && let [explicit] = segments.as_slice()
                    {
                        let binding = self
                            .binding_identity(index, &explicit.text, explicit.span.start)
                            .unwrap_or(Identity::Binding(index, explicit.span));
                        push(
                            out,
                            binding,
                            index,
                            explicit.span,
                            Role::ShorthandExplicit { field: field_name },
                            false,
                        );
                        push(
                            out,
                            Identity::Field(*structure, *field),
                            index,
                            explicit.span,
                            Role::ShorthandField {
                                explicit: explicit.text.clone(),
                            },
                            false,
                        );
                    }
                }
            }
        }
    }

    fn collect_expr(&self, index: usize, id: ExprId, out: &mut Vec<Occurrence>) {
        let module = &self.modules[index].lowered.module;
        let tables = &self.checked.module_tables[index];
        let expr = module.expr(id);
        if let Some(resolution) = tables.name_res.get(&id).copied()
            && let Some(mut identity) = self.name_identity(index, resolution, expr.span.start)
        {
            let span = terminal_name_span(expr).unwrap_or(expr.span);
            if let (NameRes::StructCtor(structure), ast::ExprKind::Name(name)) =
                (resolution, &expr.kind)
                && let Some(import) =
                    self.imported_type_identity_for(index, name, TypeDef::Struct(structure))
            {
                identity = import;
            }
            push(out, identity, index, span, Role::Token, false);
            if let NameRes::Variant(enm, _) = resolution
                && let Some(span) = enum_qualifier_span(module, expr)
            {
                let identity = enum_qualifier_is_bare(module, expr)
                    .then(|| {
                        self.imported_type_identity_for(
                            index,
                            span.text(&self.modules[index].source),
                            TypeDef::Enum(enm),
                        )
                    })
                    .flatten()
                    .unwrap_or(Identity::Enum(enm));
                push(out, identity, index, span, Role::Token, false);
            }
        }
        match &expr.kind {
            ast::ExprKind::Field { base, name, .. } => {
                if let Some(field) = tables.field_res.get(&id).copied()
                    && let Some(structure) = self.receiver_struct(index, *base)
                {
                    push(
                        out,
                        Identity::Field(structure, field),
                        index,
                        name.span,
                        Role::Token,
                        false,
                    );
                }
                self.collect_import_base(index, *base, out);
            }
            ast::ExprKind::MethodCall {
                base, name, args, ..
            } => {
                if let Some(call) = tables.call_res.get(&id) {
                    if let Some(identity) = target_identity(call.target) {
                        push(out, identity, index, name.span, Role::Token, false);
                    }
                    if let CallTarget::Variant(enm, _) = call.target
                        && let Some(span) = terminal_name_span(module.expr(*base))
                    {
                        let identity = matches!(module.expr(*base).kind, ast::ExprKind::Name(_))
                            .then(|| {
                                self.imported_type_identity_for(
                                    index,
                                    span.text(&self.modules[index].source),
                                    TypeDef::Enum(enm),
                                )
                            })
                            .flatten()
                            .unwrap_or(Identity::Enum(enm));
                        push(out, identity, index, span, Role::Token, false);
                    }
                    self.collect_call_arguments(index, call.target, &call.args, args, out);
                }
                if let Some(field) = tables.field_res.get(&id).copied()
                    && let Some(structure) = self.receiver_struct(index, *base)
                {
                    push(
                        out,
                        Identity::Field(structure, field),
                        index,
                        name.span,
                        Role::Token,
                        false,
                    );
                }
                self.collect_import_base(index, *base, out);
            }
            ast::ExprKind::Call { callee, args, .. } => {
                if let Some(call) = tables.call_res.get(&id) {
                    let callee = module.expr(*callee);
                    if let Some(mut identity) = target_identity(call.target) {
                        let span = terminal_name_span(callee).unwrap_or(callee.span);
                        if let (CallTarget::StructCtor(structure), ast::ExprKind::Name(name)) =
                            (call.target, &callee.kind)
                            && let Some(import) = self.imported_type_identity_for(
                                index,
                                name,
                                TypeDef::Struct(structure),
                            )
                        {
                            identity = import;
                        }
                        push(out, identity, index, span, Role::Token, false);
                    }
                    if let CallTarget::Variant(enm, _) = call.target
                        && let Some(span) = enum_qualifier_span(module, callee)
                    {
                        let identity = enum_qualifier_is_bare(module, callee)
                            .then(|| {
                                self.imported_type_identity_for(
                                    index,
                                    span.text(&self.modules[index].source),
                                    TypeDef::Enum(enm),
                                )
                            })
                            .flatten()
                            .unwrap_or(Identity::Enum(enm));
                        push(out, identity, index, span, Role::Token, false);
                    }
                    self.collect_call_arguments(index, call.target, &call.args, args, out);
                }
            }
            _ => {}
        }
    }

    fn collect_call_arguments(
        &self,
        index: usize,
        target: CallTarget,
        sources: &[ArgSource],
        args: &[ast::Arg],
        out: &mut Vec<Occurrence>,
    ) {
        for (parameter, source) in sources.iter().enumerate() {
            let ArgSource::Given(argument) = source else {
                continue;
            };
            let Some(argument) = args.get(*argument as usize) else {
                continue;
            };
            match target {
                CallTarget::Fn(function) => {
                    if let Some(label) = &argument.label
                        && let Some(identity) = self.parameter_identity(function, parameter)
                    {
                        push(out, identity, index, label.span, Role::Token, false);
                    }
                }
                CallTarget::StructCtor(structure) => {
                    let field = parameter as u32;
                    if let Some(label) = &argument.label {
                        push(
                            out,
                            Identity::Field(structure, field),
                            index,
                            label.span,
                            Role::Token,
                            false,
                        );
                    } else if let ast::ExprKind::Name(explicit) =
                        &self.modules[index].lowered.module.expr(argument.value).kind
                    {
                        let span = self.modules[index].lowered.module.expr(argument.value).span;
                        if let Some(resolution) = self.checked.module_tables[index]
                            .name_res
                            .get(&argument.value)
                            .copied()
                            && let Some(identity) =
                                self.name_identity(index, resolution, span.start)
                        {
                            let field_name = self.checked.world.struct_info(structure).fields
                                [field as usize]
                                .0
                                .clone();
                            push(
                                out,
                                identity,
                                index,
                                span,
                                Role::ShorthandExplicit { field: field_name },
                                false,
                            );
                            push(
                                out,
                                Identity::Field(structure, field),
                                index,
                                span,
                                Role::ShorthandField {
                                    explicit: explicit.clone(),
                                },
                                false,
                            );
                        }
                    }
                }
                CallTarget::Builtin(_) | CallTarget::Variant(_, _) | CallTarget::Value => {}
            }
        }
    }

    fn collect_import_base(&self, index: usize, base: ExprId, out: &mut Vec<Occurrence>) {
        let module = &self.modules[index].lowered.module;
        let ast::ExprKind::Name(name) = &module.expr(base).kind else {
            return;
        };
        if self.checked.module_tables[index]
            .name_res
            .contains_key(&base)
        {
            return;
        }
        if let Some(identity) = self.import_identity(index, name) {
            push(
                out,
                identity,
                index,
                module.expr(base).span,
                Role::Token,
                false,
            );
        }
    }

    fn collect_uses(&self, index: usize, uses: &ast::UsesClause, out: &mut Vec<Occurrence>) {
        for effect in &uses.effects {
            self.collect_effect_paths(index, &effect.segments, false, out);
        }
    }

    fn collect_effect_paths(
        &self,
        index: usize,
        segments: &[ast::Name],
        declaration: bool,
        out: &mut Vec<Occurrence>,
    ) {
        let module = module_id(index);
        if !declaration
            && let Some(first) = segments.first()
            && let Some(target) = self.import_target(index, &first.text)
        {
            if let Some(identity) = self.import_identity(index, &first.text) {
                push(out, identity, index, first.span, Role::Token, false);
            }
            let standard = target.0 < crate::check::world::STD_MODULES as u32;
            for end in 2..=segments.len() {
                let relative = segments[1..end]
                    .iter()
                    .map(|segment| segment.text.as_str())
                    .collect::<Vec<_>>()
                    .join(".");
                let id = if standard {
                    self.checked.world.effects.lookup(&format!(
                        "{}.{}",
                        self.checked.world.module(target).name,
                        relative
                    ))
                } else {
                    self.checked.world.effects.lookup_in(target, &relative)
                };
                if let Some(id) = id {
                    push(
                        out,
                        Identity::Effect(id),
                        index,
                        segments[end - 1].span,
                        Role::Token,
                        false,
                    );
                }
            }
            return;
        }

        let mut path = String::new();
        for segment in segments {
            if !path.is_empty() {
                path.push('.');
            }
            path.push_str(&segment.text);
            let id = if declaration {
                self.checked.world.effects.lookup_in(module, &path)
            } else {
                let parts = path.split('.').map(str::to_string).collect::<Vec<_>>();
                self.checked.world.resolve_effect(module, &parts)
            };
            if let Some(id) = id {
                push(
                    out,
                    Identity::Effect(id),
                    index,
                    segment.span,
                    Role::Token,
                    declaration,
                );
            }
        }
    }

    fn identity_name(&self, identity: Identity) -> Option<(String, NameClass)> {
        let world = &self.checked.world;
        match identity {
            Identity::Module(index) => {
                Some((self.modules.get(index)?.name.clone(), NameClass::Snake))
            }
            Identity::ImportBinding(index, span) => Some((
                span.text(&self.modules[index].source).to_string(),
                self.import_binding_class(index, span),
            )),
            Identity::Function(id) => Some((world.fn_info(id).name.clone(), NameClass::Snake)),
            Identity::Constant(id) => Some((world.const_info(id).name.clone(), NameClass::Snake)),
            Identity::Struct(id) => {
                Some((world.struct_info(id).name.clone(), NameClass::UpperCamel))
            }
            Identity::Enum(id) => Some((world.enum_info(id).name.clone(), NameClass::UpperCamel)),
            Identity::Variant(id, variant) => Some((
                world
                    .enum_info(id)
                    .variants
                    .get(variant as usize)?
                    .0
                    .clone(),
                NameClass::UpperCamel,
            )),
            Identity::Field(id, field) => Some((
                world.struct_info(id).fields.get(field as usize)?.0.clone(),
                NameClass::Snake,
            )),
            Identity::Generic(index, span) => Some((
                span.text(&self.modules[index].source).to_string(),
                NameClass::UpperCamel,
            )),
            Identity::Binding(index, span) => Some((
                span.text(&self.modules[index].source).to_string(),
                NameClass::Binder,
            )),
            Identity::Effect(id) => Some((
                world.effects.path(id).rsplit('.').next()?.to_string(),
                NameClass::Snake,
            )),
        }
    }

    fn name_identity(&self, index: usize, resolution: NameRes, offset: u32) -> Option<Identity> {
        match resolution {
            NameRes::Local(_) | NameRes::Capture(_) => {
                let expr = self.expr_at(index, offset)?;
                let ast::ExprKind::Name(name) = &self.modules[index].lowered.module.expr(expr).kind
                else {
                    return None;
                };
                self.binding_identity(index, name, offset)
            }
            NameRes::Const(id) => Some(Identity::Constant(id)),
            NameRes::Fn(id) => Some(Identity::Function(id)),
            NameRes::Variant(id, variant) => Some(Identity::Variant(id, variant)),
            NameRes::StructCtor(id) => Some(Identity::Struct(id)),
            NameRes::Builtin(_) => None,
        }
    }

    fn binding_identity(&self, index: usize, name: &str, offset: u32) -> Option<Identity> {
        self.checked.module_tables[index]
            .bindings
            .iter()
            .filter(|binding| {
                binding.name == name
                    && binding.over.start <= offset
                    && offset <= binding.over.end
                    && (binding.decl == Span::new(offset, offset + name.len() as u32)
                        || binding.visible_from <= offset)
            })
            .min_by_key(|binding| (binding.over.len(), u32::MAX - binding.decl.start))
            .map(|binding| Identity::Binding(index, binding.decl))
    }

    fn generic_identity(&self, index: usize, name: &str, offset: u32) -> Option<Identity> {
        let module = &self.modules[index].lowered.module;
        module
            .items
            .iter()
            .filter_map(|item| match item {
                ast::Item::Struct(def) if def.span.start <= offset && offset <= def.span.end => {
                    Some((def.span, &def.generics))
                }
                ast::Item::Enum(def) if def.span.start <= offset && offset <= def.span.end => {
                    Some((def.span, &def.generics))
                }
                ast::Item::Fn(def) if def.span.start <= offset && offset <= def.span.end => {
                    Some((def.span, &def.generics))
                }
                _ => None,
            })
            .min_by_key(|(span, _)| span.len())
            .and_then(|(_, generics)| generics.iter().find(|generic| generic.name.text == name))
            .map(|generic| Identity::Generic(index, generic.name.span))
    }

    fn local_type_identity(&self, index: usize, name: &str) -> Option<Identity> {
        match self
            .checked
            .world
            .module(module_id(index))
            .types
            .get(name)?
        {
            TypeDef::Struct(id) => Some(Identity::Struct(*id)),
            TypeDef::Enum(id) => Some(Identity::Enum(*id)),
        }
    }

    fn module_type_identity(&self, module: ModuleId, name: &str) -> Option<Identity> {
        match self.checked.world.declared_type(module, name)? {
            TypeDef::Struct(id) => Some(Identity::Struct(id)),
            TypeDef::Enum(id) => Some(Identity::Enum(id)),
        }
    }

    fn import_identity(&self, index: usize, name: &str) -> Option<Identity> {
        self.modules[index]
            .lowered
            .module
            .items
            .iter()
            .find_map(|item| match item {
                ast::Item::Import(import)
                    if import
                        .bound_name()
                        .is_some_and(|binding| binding.text == name) =>
                {
                    import
                        .bound_name()
                        .map(|binding| Identity::ImportBinding(index, binding.span))
                }
                _ => None,
            })
    }

    fn imported_type_identity(&self, index: usize, name: &str) -> Option<Identity> {
        self.imported_type(index, name)?;
        self.import_identity(index, name)
    }

    fn imported_type_identity_for(
        &self,
        index: usize,
        name: &str,
        expected: TypeDef,
    ) -> Option<Identity> {
        (self.imported_type(index, name)? == expected)
            .then(|| self.import_identity(index, name))
            .flatten()
    }

    fn imported_type(&self, index: usize, name: &str) -> Option<TypeDef> {
        self.modules[index]
            .lowered
            .module
            .items
            .iter()
            .find_map(|item| match item {
                ast::Item::Import(import)
                    if import
                        .bound_name()
                        .is_some_and(|binding| binding.text == name)
                        && import.path.len() >= 2
                        && import.path.last().is_some_and(|segment| {
                            is_canonical(&segment.text, NameClass::UpperCamel)
                        }) =>
                {
                    Some(())
                }
                _ => None,
            })?;
        self.checked
            .world
            .module(module_id(index))
            .types
            .get(name)
            .copied()
    }

    fn import_binding_class(&self, index: usize, span: Span) -> NameClass {
        self.modules[index]
            .lowered
            .module
            .items
            .iter()
            .find_map(|item| match item {
                ast::Item::Import(import)
                    if import
                        .binding
                        .as_ref()
                        .is_some_and(|binding| binding.span == span) =>
                {
                    import.path.last().map(|segment| {
                        if is_canonical(&segment.text, NameClass::UpperCamel) {
                            NameClass::UpperCamel
                        } else {
                            NameClass::Snake
                        }
                    })
                }
                _ => None,
            })
            .unwrap_or(NameClass::Snake)
    }

    fn import_target(&self, index: usize, name: &str) -> Option<ModuleId> {
        self.checked
            .world
            .module(module_id(index))
            .imports
            .get(name)
            .copied()
    }

    fn parameter_identity(&self, function: FnId, parameter: usize) -> Option<Identity> {
        let info = self.checked.world.fn_info(function);
        let index = self.module_index(info.module)?;
        let pat = info.params.get(parameter)?.pattern;
        let ast::PatKind::Path {
            segments,
            args: None,
        } = &self.modules[index].lowered.module.pat(pat).kind
        else {
            return None;
        };
        let [name] = segments.as_slice() else {
            return None;
        };
        Some(Identity::Binding(index, name.span))
    }

    fn receiver_struct(&self, index: usize, expr: ExprId) -> Option<StructId> {
        match self.checked.module_tables[index].expr_tys.get(&expr)? {
            Ty::Struct(id, _) => Some(*id),
            Ty::Enum(id, args) if *id == self.checked.world.option => match args.first()? {
                Ty::Struct(id, _) => Some(*id),
                _ => None,
            },
            _ => None,
        }
    }

    fn struct_id(&self, module: ModuleId, span: Span) -> Option<StructId> {
        self.checked
            .world
            .structs
            .iter()
            .position(|info| info.module == module && info.name_span == span)
            .map(|id| StructId(id as u32))
    }

    fn enum_id(&self, module: ModuleId, span: Span) -> Option<EnumId> {
        self.checked
            .world
            .enums
            .iter()
            .position(|info| info.module == module && info.name_span == span)
            .map(|id| EnumId(id as u32))
    }

    fn const_id(&self, module: ModuleId, span: Span) -> Option<ConstId> {
        self.checked
            .world
            .consts
            .iter()
            .position(|info| info.module == module && info.name_span == span)
            .map(|id| ConstId(id as u32))
    }
}

fn target_at(occurrences: &[Occurrence], module: usize, offset: u32) -> Option<Identity> {
    occurrences
        .iter()
        .filter(|occurrence| {
            occurrence.module == module
                && occurrence.span.start <= offset
                && offset <= occurrence.span.end
        })
        .min_by_key(|occurrence| {
            let implicit = matches!(occurrence.role, Role::ShorthandField { .. });
            (occurrence.span.len(), implicit, !occurrence.declaration)
        })
        .map(|occurrence| occurrence.identity)
}

fn target_identity(target: CallTarget) -> Option<Identity> {
    match target {
        CallTarget::Fn(id) => Some(Identity::Function(id)),
        CallTarget::StructCtor(id) => Some(Identity::Struct(id)),
        CallTarget::Variant(id, variant) => Some(Identity::Variant(id, variant)),
        CallTarget::Builtin(_) | CallTarget::Value => None,
    }
}

fn type_identity(definition: TypeDef) -> Identity {
    match definition {
        TypeDef::Struct(id) => Identity::Struct(id),
        TypeDef::Enum(id) => Identity::Enum(id),
    }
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

fn push(
    out: &mut Vec<Occurrence>,
    identity: Identity,
    module: usize,
    span: Span,
    role: Role,
    declaration: bool,
) {
    out.push(Occurrence {
        identity,
        module,
        span,
        role,
        declaration,
    });
}

fn module_id(index: usize) -> ModuleId {
    ModuleId((index + crate::check::world::STD_MODULES) as u32)
}

fn error_counts(checked: &crate::check::Checked) -> HashMap<&'static str, usize> {
    let mut counts = HashMap::new();
    for diagnostic in checked
        .module_tables
        .iter()
        .flat_map(|tables| &tables.diagnostics)
        .filter(|diagnostic| diagnostic.severity == Severity::Error)
    {
        *counts.entry(diagnostic.code).or_insert(0) += 1;
    }
    counts
}

fn virtual_project_entry(modules: &[project::ModuleData]) -> Option<usize> {
    let mut candidates: Vec<usize> = modules
        .iter()
        .enumerate()
        .filter_map(|(index, module)| (!module.is_prelude()).then_some(index))
        .collect();
    candidates.sort_by(|left, right| {
        let left = Path::new(&modules[*left].path);
        let right = Path::new(&modules[*right].path);
        project_dir_rank(left)
            .cmp(&project_dir_rank(right))
            .then_with(|| left.cmp(right))
    });
    candidates
        .iter()
        .copied()
        .find(|index| modules[*index].name == "main")
        .or_else(|| candidates.first().copied())
}

fn project_dir_rank(path: &Path) -> u8 {
    match path
        .parent()
        .and_then(Path::file_name)
        .and_then(|name| name.to_str())
    {
        Some("src") => 0,
        Some("tests") => 1,
        _ => 2,
    }
}

fn same_semantics(before: &crate::check::Checked, after: &crate::check::Checked) -> bool {
    // An errored baseline never ran the linear pass, so it computed neither
    // effect summaries nor linear-temp slots; compare those only once the
    // baseline is sound.
    let errored = before.has_errors();
    let same_effects = errored
        || before.effects.fns == after.effects.fns && before.effects.tests == after.effects.tests;
    if before.entry != after.entry
        || before.main_fn() != after.main_fn()
        || !same_effects
        || before.module_tables.len() != after.module_tables.len()
        || before.const_tys != after.const_tys
        || before.world.structs.len() != after.world.structs.len()
        || before.world.enums.len() != after.world.enums.len()
        || before.world.fns.len() != after.world.fns.len()
        || before.world.consts.len() != after.world.consts.len()
        || before.world.tests.len() != after.world.tests.len()
    {
        return false;
    }
    for (before, after) in before.module_tables.iter().zip(&after.module_tables) {
        if before.name_res != after.name_res
            || !same_calls(&before.call_res, &after.call_res)
            || before.call_type_args != after.call_type_args
            || before.field_res != after.field_res
            || !same_patterns(&before.pat_res, &after.pat_res)
            || before.index_kind != after.index_kind
            || before.iter_slots != after.iter_slots
            || before.opt_flatten != after.opt_flatten
            || before.float_exprs != after.float_exprs
            || before.linear_exprs != after.linear_exprs
            || before.linear_pats != after.linear_pats
            || before.expr_tys != after.expr_tys
            || before.pat_tys != after.pat_tys
            || !same_bodies(&before.bodies, &after.bodies, errored)
            || !same_closures(&before.closures, &after.closures)
        {
            return false;
        }
    }
    for (before, after) in before.world.structs.iter().zip(&after.world.structs) {
        if before.module != after.module
            || before.generics != after.generics
            || before.bounds != after.bounds
            || before
                .fields
                .iter()
                .map(|(_, ty)| ty)
                .ne(after.fields.iter().map(|(_, ty)| ty))
            || before.is_pub != after.is_pub
            || before.is_opaque != after.is_opaque
            || before.is_resource != after.is_resource
            || before.close != after.close
        {
            return false;
        }
    }
    for (before, after) in before.world.enums.iter().zip(&after.world.enums) {
        if before.module != after.module
            || before.generics != after.generics
            || before.bounds != after.bounds
            || before
                .variants
                .iter()
                .map(|(_, payload)| payload)
                .ne(after.variants.iter().map(|(_, payload)| payload))
            || before.is_pub != after.is_pub
            || before.is_opaque != after.is_opaque
        {
            return false;
        }
    }
    for (before, after) in before.world.fns.iter().zip(&after.world.fns) {
        if before.module != after.module
            || before.site != after.site
            || before.generics != after.generics
            || before.bounds != after.bounds
            || before.params.len() != after.params.len()
            || before
                .params
                .iter()
                .zip(&after.params)
                .any(|(before, after)| {
                    before.inout != after.inout
                        || before.ty != after.ty
                        || before.default != after.default
                        || before.nonescaping != after.nonescaping
                })
            || before.ret != after.ret
            || before.declared_effects != after.declared_effects
            || before.effect_params != after.effect_params
            || before.body != after.body
            || before.is_pub != after.is_pub
        {
            return false;
        }
    }
    for (before, after) in before.world.tests.iter().zip(&after.world.tests) {
        if before.module != after.module || before.body != after.body {
            return false;
        }
    }
    before
        .world
        .consts
        .iter()
        .zip(&after.world.consts)
        .all(|(before, after)| {
            before.module == after.module
                && before.annotation == after.annotation
                && before.value == after.value
                && before.is_pub == after.is_pub
        })
}

fn same_bodies(
    before: &HashMap<ExprId, crate::check::BodyInfo>,
    after: &HashMap<ExprId, crate::check::BodyInfo>,
    errored: bool,
) -> bool {
    before.len() == after.len()
        && before.iter().all(|(expr, before)| {
            after.get(expr).is_some_and(|after| {
                let same_slots = if errored {
                    // The sound side appended linear-temp slots the errored
                    // baseline never allocated; the shared prefix must agree.
                    before.slots <= after.slots && after.slot_tys.starts_with(&before.slot_tys)
                } else {
                    before.slots == after.slots && before.slot_tys == after.slot_tys
                };
                same_slots && before.cells == after.cells
            })
        })
}

fn same_closures(
    before: &HashMap<ExprId, crate::check::ClosureInfo>,
    after: &HashMap<ExprId, crate::check::ClosureInfo>,
) -> bool {
    before.len() == after.len()
        && before.iter().all(|(expr, before)| {
            after.get(expr).is_some_and(|after| {
                before.escaping == after.escaping
                    && before.captures == after.captures
                    && before.capture_cells == after.capture_cells
            })
        })
}

fn same_calls(
    before: &HashMap<ExprId, crate::check::CallRes>,
    after: &HashMap<ExprId, crate::check::CallRes>,
) -> bool {
    before.len() == after.len()
        && before.iter().all(|(expr, before)| {
            after
                .get(expr)
                .is_some_and(|after| before.target == after.target && before.args == after.args)
        })
}

fn same_patterns(before: &HashMap<PatId, PatRes>, after: &HashMap<PatId, PatRes>) -> bool {
    before.len() == after.len()
        && before.iter().all(|(pat, before)| {
            after.get(pat).is_some_and(|after| match (before, after) {
                (PatRes::Binding(before), PatRes::Binding(after)) => before == after,
                (
                    PatRes::Variant {
                        enm: before_enum,
                        variant: before_variant,
                    },
                    PatRes::Variant {
                        enm: after_enum,
                        variant: after_variant,
                    },
                ) => before_enum == after_enum && before_variant == after_variant,
                (
                    PatRes::Struct {
                        id: before_id,
                        fields: before_fields,
                    },
                    PatRes::Struct {
                        id: after_id,
                        fields: after_fields,
                    },
                ) => before_id == after_id && before_fields == after_fields,
                _ => false,
            })
        })
}

fn same_path(left: &Path, right: &Path) -> bool {
    project::same_file(&left.to_string_lossy(), &right.to_string_lossy())
}

fn failure(code: &'static str, message: &str) -> RenameError {
    RenameError::Rejected(RenameFailure {
        code,
        message: message.to_string(),
    })
}
