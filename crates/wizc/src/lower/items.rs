use NodeKind as N;
use TokenKind as T;

use crate::ast::{
    Block, ClauseWord, ConformDef, ConstDef, EffectDef, EffectPath, EnumDef, ExprKind, Field,
    FnDef, ForeignClause, ForeignDef, ForeignKind, ForeignMember, GenericParam, Import,
    InterfaceDef, Item, MemberKind, Name, Param, Requirement, Stmt, StmtKind, StrPart, StructDef,
    TestDef, TypeId, TypeRefKind, UsesClause, Variant,
};
use crate::compiler_control::CompilerError;
use crate::db::phase::scan;
use crate::syntax::kind::NodeKind;
use crate::syntax::token::TokenKind;
use crate::syntax::tree::NodeId;
use wizir::ids::ItemId;
use wizir::span::Span;

use super::build::push;

pub(crate) const TEST_ROOT: &str = "%test_root";
use super::{Lowerer, is_type_kind, walk};

impl Lowerer<'_, '_, '_> {
    /// The next item number after lowering the items under `root`, numbered from `next_item`.
    pub(super) fn module_from(
        &mut self,
        root: NodeId,
        mut next_item: u32,
    ) -> Result<u32, CompilerError> {
        let mut saw_main = false;
        for child in self.nodes(root, |_| true)? {
            self.meter.work(1)?;
            let kind = self.kind(child)?;
            if !matches!(
                kind,
                N::ImportItem
                    | N::StructItem
                    | N::EnumItem
                    | N::FnItem
                    | N::ConstItem
                    | N::TestItem
                    | N::EffectItem
                    | N::InterfaceItem
                    | N::ConformItem
                    | N::ForeignItem
            ) {
                continue;
            }
            let main = if kind == N::FnItem && !saw_main {
                self.spelled(&self.item_name(child)?.text, "main")?
            } else {
                false
            };
            self.closure_owner = if main {
                saw_main = true;
                ItemId::Main
            } else {
                self.take_item_number(&mut next_item)?
            };
            self.next_closure = 0;
            match kind {
                N::ImportItem => self.import_item(child)?,
                N::StructItem => self.struct_item(child)?,
                N::EnumItem => self.enum_item(child)?,
                N::FnItem => self.fn_item(child, None)?,
                N::ConstItem => self.const_item(child)?,
                N::TestItem => self.test_item(child)?,
                N::EffectItem => self.effect_item(child)?,
                N::InterfaceItem => self.interface_item(child)?,
                N::ConformItem => self.conform_item(child, &mut next_item)?,
                N::ForeignItem => self.foreign_item(child)?,
                _ => unreachable!("only item nodes reach item lowering"),
            }
        }
        Ok(next_item)
    }

    pub(super) fn generics(&mut self, node: NodeId) -> Result<Vec<GenericParam>, CompilerError> {
        let Some(list) = self.node_of(node, N::GenericParamList)? else {
            return Ok(Vec::new());
        };
        let mut params = Vec::new();
        let mut capacity = 0;
        for param in self.nodes(list, |kind| kind == N::GenericParam)? {
            self.meter.work(1)?;
            let resource = self.token_of(param, T::Resource)?.map(|token| token.span);
            let name = self
                .idents(param)?
                .into_iter()
                .nth(usize::from(resource.is_some()));
            let name = match name {
                Some(name) => name,
                None => Name {
                    text: String::new(),
                    span: self.span(param)?,
                },
            };
            let mut bounds = Vec::new();
            let mut bounds_capacity = 0;
            for bound in self.nodes(param, is_type_kind)? {
                self.meter.work(1)?;
                let bound = self.lower_type(bound)?;
                push(self.meter, &mut bounds, &mut bounds_capacity, bound)?;
            }
            self.meter.nodes(1)?;
            push(
                self.meter,
                &mut params,
                &mut capacity,
                GenericParam {
                    name,
                    resource,
                    bounds,
                },
            )?;
        }
        Ok(params)
    }

    pub(super) fn uses_of(&mut self, node: NodeId) -> Result<Option<UsesClause>, CompilerError> {
        self.node_of(node, N::UsesClause)?
            .map(|clause| self.uses_clause(clause))
            .transpose()
    }

    pub(super) fn signature_end(
        &self,
        node: NodeId,
        return_type: Option<NodeId>,
        name: &Name,
    ) -> Result<u32, CompilerError> {
        if let Some(return_type) = return_type {
            return Ok(self.span(return_type)?.end);
        }
        Ok(match self.node_of(node, N::ParamList)? {
            Some(params) => self.span(params)?.end,
            None => name.span.end,
        })
    }

    fn take_item_number(&self, next_item: &mut u32) -> Result<ItemId, CompilerError> {
        let owner = ItemId::Item(*next_item);
        *next_item = next_item
            .checked_add(1)
            .ok_or_else(|| self.meter.overflow_error())?;
        Ok(owner)
    }

    fn import_item(&mut self, node: NodeId) -> Result<(), CompilerError> {
        self.module.import_edges = self
            .module
            .import_edges
            .checked_add(1)
            .ok_or_else(|| self.meter.overflow_error())?;
        let binding = self.import_binding(node)?;
        let declaration_end = self
            .token_of(node, T::Import)?
            .map_or(self.span(node)?.start, |token| token.span.end);
        let mut tokens = self.children(node)?;
        let mut path = Vec::new();
        let mut capacity = 0;
        while let Some(token) = tokens.next_token()? {
            if token.kind.is_word() && token.span.start >= declaration_end {
                push(self.meter, &mut path, &mut capacity, self.name(token)?)?;
            }
        }
        if let [root, module, ..] = path.as_slice()
            && root.text.len() == 3
            && module.text.len() == 4
            && scan::starts_with(self.meter, &root.text, "std")?
            && scan::starts_with(self.meter, &module.text, "json")?
        {
            self.imports_json = true;
        }
        let span = self.span(node)?;
        self.meter.nodes(1)?;
        self.push_item(Item::Import(Import {
            path,
            binding,
            span,
        }))
    }

    fn struct_item(&mut self, node: NodeId) -> Result<(), CompilerError> {
        let public = self.item_has_prefix(node, T::Pub)?;
        let name = self.item_name(node)?;
        let generics = self.generics(node)?;
        let mut fields = Vec::new();
        let mut capacity = 0;
        for field in self.nodes(node, |kind| kind == N::FieldDef)? {
            self.meter.work(1)?;
            let Some(name) = self.first_ident(field)? else {
                continue;
            };
            let ty = self.lower_type_opt(self.type_child(field)?, self.span(field)?)?;
            let external = self.external_name(field)?;
            self.meter.nodes(1)?;
            push(
                self.meter,
                &mut fields,
                &mut capacity,
                Field { name, ty, external },
            )?;
        }
        self.check_external_names(&fields.iter().map(|field| (&field.name, &field.external)))?;
        let span = self.span(node)?;
        let docs = self.docs(node)?;
        let resource = self
            .item_declaration(node)?
            .is_some_and(|token| token.kind == T::Resource);
        let opaque = self.item_has_prefix(node, T::Opaque)?;
        self.meter.nodes(1)?;
        self.push_item(Item::Struct(StructDef {
            docs,
            resource,
            opaque,
            name,
            generics,
            fields,
            public,
            span,
        }))
    }

    fn enum_item(&mut self, node: NodeId) -> Result<(), CompilerError> {
        let public = self.item_has_prefix(node, T::Pub)?;
        let name = self.item_name(node)?;
        let generics = self.generics(node)?;
        let mut variants = Vec::new();
        let mut capacity = 0;
        for variant in self.nodes(node, |kind| kind == N::VariantDef)? {
            self.meter.work(1)?;
            let Some(name) = self.first_ident(variant)? else {
                continue;
            };
            let variant = self.variant(variant, name)?;
            push(self.meter, &mut variants, &mut capacity, variant)?;
        }
        let span = self.span(node)?;
        let docs = self.docs(node)?;
        let opaque = self.item_has_prefix(node, T::Opaque)?;
        self.meter.nodes(1)?;
        self.push_item(Item::Enum(EnumDef {
            docs,
            opaque,
            name,
            generics,
            variants,
            public,
            span,
        }))
    }

    fn fn_item(&mut self, node: NodeId, conformance: Option<u32>) -> Result<(), CompilerError> {
        let public = self.item_has_prefix(node, T::Pub)?;
        let name = self.item_name(node)?;
        let generics = self.generics(node)?;
        let params = self.params_of(node)?;
        let return_node = self.type_child(node)?;
        let return_type = return_node.map(|node| self.lower_type(node)).transpose()?;
        let uses = self.uses_of(node)?;
        let signature_end = self.signature_end(node, return_node, &name)?;
        let span = self.span(node)?;
        let after = Span::new(span.end, span.end);
        let body = self.lower_expr_opt(self.node_of(node, N::Block)?, after)?;
        let docs = self.docs(node)?;
        self.meter.nodes(1)?;
        self.push_item(Item::Fn(FnDef {
            site: self.closure_owner,
            docs,
            name,
            generics,
            params,
            return_type,
            uses,
            signature_end,
            body,
            public,
            span,
            conformance,
        }))
    }

    fn const_item(&mut self, node: NodeId) -> Result<(), CompilerError> {
        let public = self.item_has_prefix(node, T::Pub)?;
        let name = self.item_name(node)?;
        let ty = self
            .type_child(node)?
            .map(|node| self.lower_type(node))
            .transpose()?;
        let written = if self.has(node, T::Eq)? {
            self.expr_after(node, T::Eq)?
        } else {
            None
        };
        let value = self.lower_expr_opt(written, self.span(node)?)?;
        let span = self.span(node)?;
        let docs = self.docs(node)?;
        self.meter.nodes(1)?;
        self.push_item(Item::Const(ConstDef {
            docs,
            name,
            ty,
            value,
            public,
            span,
        }))
    }

    fn test_item(&mut self, node: NodeId) -> Result<(), CompilerError> {
        let span = self.span(node)?;
        let mut name = String::new();
        let mut capacity = 0;
        if let Some(string) = self.node_of(node, N::StringExpr)? {
            for part in self.string_parts(string)? {
                self.meter.work(1)?;
                match part {
                    StrPart::Text(text) => {
                        self.meter.append_text(&mut name, &mut capacity, &text)?;
                    }
                    StrPart::Hole { .. } => self.error(
                        "test-name-hole",
                        self.span(string)?,
                        format_args!("test names are plain strings: no `{{}}` holes"),
                    )?,
                }
            }
        }
        let after = Span::new(span.end, span.end);
        let mut body = self.lower_expr_opt(self.node_of(node, N::Block)?, after)?;
        let params = self.params_of(node)?;
        let caps = |ty: TypeId| {
            matches!(
                &self.module.ty(ty).kind,
                TypeRefKind::Path { segments, args }
                    if args.is_empty() && matches!(&segments[..], [name] if name.text == "Caps")
            )
        };
        let refused = params.len() > 1
            || params.iter().any(|param| {
                param.inout || param.read || param.default.is_some() || !caps(param.ty)
            });
        if refused {
            self.error(
                "test-signature",
                span,
                format_args!("a test takes one parameter, `name: Caps`"),
            )?;
        }
        let mut statements = Vec::new();
        let mut statement_capacity = 0;
        for param in params {
            // The capability reaches the body with no text of its own, so no position in the file is inside the call.
            let written = self.module.pat(param.pat).span;
            let unwritten = Span::new(written.start, written.start);
            // A refused parameter is a name whose type nothing says.
            let value = if refused {
                ExprKind::Missing(Vec::new())
            } else {
                ExprKind::Call {
                    callee: self.alloc_expr(ExprKind::Name(TEST_ROOT.to_string()), unwritten)?,
                    type_args: Vec::new(),
                    args: Vec::new(),
                }
            };
            let value = self.alloc_expr(value, unwritten)?;
            let bind = Stmt {
                kind: StmtKind::Let {
                    mutable: false,
                    target: param.pat,
                    ty: (!refused).then_some(param.ty),
                    value,
                },
                span: written,
            };
            self.meter.nodes(1)?;
            push(self.meter, &mut statements, &mut statement_capacity, bind)?;
        }
        if !statements.is_empty() {
            let whole = self.module.expr(body).span;
            body = self.alloc_expr(
                ExprKind::Block(Block {
                    statements,
                    tail: Some(body),
                }),
                whole,
            )?;
        }
        self.meter.nodes(1)?;
        self.push_item(Item::Test(TestDef { name, body, span }))
    }

    fn effect_item(&mut self, node: NodeId) -> Result<(), CompilerError> {
        let public = self.item_has_prefix(node, T::Pub)?;
        let Some(path) = self.node_of(node, N::EffectPath)? else {
            return Ok(());
        };
        let span = self.span(node)?;
        let path = self.idents(path)?;
        self.meter.nodes(1)?;
        self.push_item(Item::Effect(EffectDef { path, public, span }))
    }

    fn interface_item(&mut self, node: NodeId) -> Result<(), CompilerError> {
        let public = self.item_has_prefix(node, T::Pub)?;
        let name = self.item_name(node)?;
        let generics = self.generics(node)?;
        let mut requirements = Vec::new();
        let mut capacity = 0;
        for requirement in self.nodes(node, |kind| kind == N::RequirementItem)? {
            self.meter.work(1)?;
            let requirement = self.requirement(requirement)?;
            push(self.meter, &mut requirements, &mut capacity, requirement)?;
        }
        let span = self.span(node)?;
        let docs = self.docs(node)?;
        self.meter.nodes(1)?;
        self.push_item(Item::Interface(InterfaceDef {
            docs,
            name,
            generics,
            requirements,
            public,
            span,
        }))
    }

    /// The conformance is one item and each of its functions another, so a function is reached by name and by dot like any other.
    fn conform_item(&mut self, node: NodeId, next_item: &mut u32) -> Result<(), CompilerError> {
        let (target, generics) = match self.node_of(node, N::ConformTarget)? {
            Some(target) => (self.idents(target)?, self.generics(target)?),
            None => (Vec::new(), Vec::new()),
        };
        let interface = self.lower_type_opt(self.type_child(node)?, self.span(node)?)?;
        let span = self.span(node)?;
        let conformance =
            u32::try_from(self.module.items.len()).map_err(|_| self.meter.overflow_error())?;
        self.meter.nodes(1)?;
        self.push_item(Item::Conform(ConformDef {
            target,
            generics,
            interface,
            span,
        }))?;
        for function in self.nodes(node, |kind| kind == N::FnItem)? {
            self.meter.work(1)?;
            self.closure_owner = self.take_item_number(next_item)?;
            self.next_closure = 0;
            self.fn_item(function, Some(conformance))?;
        }
        Ok(())
    }

    fn foreign_item(&mut self, node: NodeId) -> Result<(), CompilerError> {
        let public = self.item_has_prefix(node, T::Pub)?;
        let kind = match self.item_declaration(node)? {
            Some(word) if word.kind == T::Reserved => ForeignKind::Component,
            _ => ForeignKind::Binding,
        };
        let name = self.item_name(node)?;
        let origin = match self.string_child(node)? {
            Some(string) => self.string_word(string)?,
            None => name.clone(),
        };
        let mut clauses = Vec::new();
        let mut clauses_capacity = 0;
        let mut members: Vec<ForeignMember> = Vec::new();
        let mut members_capacity = 0;
        for child in self.nodes(node, |kind| {
            matches!(
                kind,
                N::ForeignClause | N::ForeignMember | N::MemberClause | N::UsesClause
            )
        })? {
            self.meter.work(1)?;
            match self.kind(child)? {
                N::ForeignClause => {
                    let clause = self.foreign_clause(child)?;
                    push(self.meter, &mut clauses, &mut clauses_capacity, clause)?;
                }
                N::ForeignMember => {
                    let member = self.foreign_member(child)?;
                    push(self.meter, &mut members, &mut members_capacity, member)?;
                }
                N::UsesClause => match members.last_mut() {
                    Some(member) if member.uses.is_none() => {
                        member.uses = Some(self.uses_clause(child)?);
                    }
                    _ => self.error(
                        "foreign-unknown-clause",
                        self.span(child)?,
                        format_args!("`uses` belongs below the signature of a function, once"),
                    )?,
                },
                _ => {
                    let clause = self.foreign_clause(child)?;
                    match members.last_mut() {
                        Some(member) => member.clauses.push(clause),
                        None => clauses.push(clause),
                    }
                }
            }
        }
        let span = self.span(node)?;
        let docs = self.docs(node)?;
        self.meter.nodes(1)?;
        self.push_item(Item::Foreign(ForeignDef {
            docs,
            kind,
            name,
            origin,
            clauses,
            members,
            public,
            span,
        }))
    }

    fn foreign_member(&mut self, member: NodeId) -> Result<ForeignMember, CompilerError> {
        let kind = match self.item_declaration(member)?.map(|token| token.kind) {
            Some(T::Import) => MemberKind::Import,
            Some(T::Resource) => MemberKind::Resource,
            _ => MemberKind::Fn,
        };
        let name = self.item_name(member)?;
        let params = self.params_of(member)?;
        let return_type = if self.has(member, T::Arrow)? {
            self.type_child(member)?
                .map(|node| self.lower_type(node))
                .transpose()?
        } else {
            None
        };
        let uses = self.uses_of(member)?;
        let mut methods = Vec::new();
        let mut capacity = 0;
        for method in self.nodes(member, |kind| kind == N::ForeignMember)? {
            self.meter.work(1)?;
            let method = self.foreign_member(method)?;
            push(self.meter, &mut methods, &mut capacity, method)?;
        }
        let span = self.span(member)?;
        self.meter.nodes(1)?;
        Ok(ForeignMember {
            kind,
            name,
            params,
            return_type,
            uses,
            clauses: Vec::new(),
            methods,
            span,
        })
    }

    fn foreign_clause(&mut self, node: NodeId) -> Result<ForeignClause, CompilerError> {
        let span = self.span(node)?;
        let key = match self.idents(node)?.into_iter().next() {
            Some(key) => key,
            None => self.item_name(node)?,
        };
        let mut words = Vec::new();
        let mut capacity = 0;
        for child in self.nodes(node, |kind| {
            matches!(kind, N::ClauseWord | N::StringExpr | N::RejectedStringExpr)
        })? {
            self.meter.work(1)?;
            let word = if self.kind(child)? == N::ClauseWord {
                let span = self.span(child)?;
                ClauseWord {
                    text: self.meter.copy_text(span.text(self.source))?,
                    string: false,
                    span,
                }
            } else {
                let text = self.string_word(child)?;
                ClauseWord {
                    text: text.text,
                    string: true,
                    span: text.span,
                }
            };
            self.meter.nodes(1)?;
            push(self.meter, &mut words, &mut capacity, word)?;
        }
        self.meter.nodes(1)?;
        Ok(ForeignClause { key, words, span })
    }

    /// A plain string of a foreign declaration: no `{}` holes.
    fn string_word(&mut self, string: NodeId) -> Result<Name, CompilerError> {
        let span = self.span(string)?;
        let mut text = String::new();
        let mut capacity = 0;
        for part in self.string_parts(string)? {
            self.meter.work(1)?;
            match part {
                StrPart::Text(part) => self.meter.append_text(&mut text, &mut capacity, &part)?,
                StrPart::Hole { .. } => self.error(
                    "foreign-string-hole",
                    span,
                    format_args!("a string in a foreign declaration is plain: no `{{}}` holes"),
                )?,
            }
        }
        self.meter.nodes(1)?;
        Ok(Name { text, span })
    }

    fn uses_clause(&mut self, node: NodeId) -> Result<UsesClause, CompilerError> {
        let mut effects = Vec::new();
        let mut capacity = 0;
        for path in self.nodes(node, |kind| kind == N::EffectPath)? {
            self.meter.work(1)?;
            let segments = self.idents(path)?;
            let span = self.span(path)?;
            self.meter.nodes(1)?;
            push(
                self.meter,
                &mut effects,
                &mut capacity,
                EffectPath { segments, span },
            )?;
        }
        let span = self.span(node)?;
        self.meter.nodes(1)?;
        Ok(UsesClause { effects, span })
    }

    fn import_binding(&self, node: NodeId) -> Result<Option<Name>, CompilerError> {
        let Some(binding) = self.node_of(node, N::ImportBinding)? else {
            return Ok(None);
        };
        let Some(marker) = self.token_of(binding, T::As)? else {
            return Ok(None);
        };
        self.find_token(binding, |token| {
            token.span.start >= marker.span.end && token.kind.is_word()
        })?
        .map(|token| self.name(token))
        .transpose()
    }

    /// A field's `as "key"`: a plain string, with no holes.
    fn external_name(&mut self, field: NodeId) -> Result<Option<Name>, CompilerError> {
        let Some(string) = self.node_of(field, N::StringExpr)? else {
            return Ok(None);
        };
        let span = self.span(string)?;
        let mut text = String::new();
        let mut capacity = 0;
        for part in self.string_parts(string)? {
            self.meter.work(1)?;
            match part {
                StrPart::Text(part) => self.meter.append_text(&mut text, &mut capacity, &part)?,
                StrPart::Hole { .. } => {
                    self.error(
                        "external-name",
                        span,
                        format_args!("an external name is a plain string: no `{{}}` holes"),
                    )?;
                    return Ok(None);
                }
            }
        }
        if text.is_empty() {
            self.error(
                "external-name",
                span,
                format_args!("an external name is not empty"),
            )?;
            return Ok(None);
        }
        Ok(Some(Name { text, span }))
    }

    /// Two fields a format would write under one name.
    fn check_external_names<'fields>(
        &mut self,
        fields: &(impl Iterator<Item = (&'fields Name, &'fields Option<Name>)> + Clone),
    ) -> Result<(), CompilerError> {
        for (index, (name, external)) in fields.clone().enumerate() {
            let written = external.as_ref().unwrap_or(name);
            for (earlier, earlier_external) in fields.clone().take(index) {
                self.meter.work(1)?;
                // Two fields of one name are `duplicate-field` already.
                if external.is_none() && earlier_external.is_none() {
                    continue;
                }
                let other = earlier_external.as_ref().unwrap_or(earlier);
                if !crate::compiler_control::materialize::text_eq(
                    self.meter,
                    &other.text,
                    &written.text,
                )? {
                    continue;
                }
                self.error(
                    "duplicate-external-name",
                    written.span,
                    format_args!(
                        "`{}` and `{}` would both be written as `{}`: give one of them its own name with `as \"key\"`",
                        earlier.text, name.text, written.text
                    ),
                )?;
                break;
            }
        }
        Ok(())
    }

    fn variant(&mut self, variant: NodeId, name: Name) -> Result<Variant, CompilerError> {
        let mut payload = Vec::new();
        let mut payload_capacity = 0;
        let mut labels = Vec::new();
        let mut labels_capacity = 0;
        let mut externals = Vec::new();
        let mut externals_capacity = 0;
        let mut positional = false;
        for child in self.nodes(variant, |kind| is_type_kind(kind) || kind == N::FieldDef)? {
            self.meter.work(1)?;
            let ty = if self.kind(child)? == N::FieldDef {
                let Some(label) = self.first_ident(child)? else {
                    continue;
                };
                push(self.meter, &mut labels, &mut labels_capacity, label)?;
                let external = self.external_name(child)?;
                push(
                    self.meter,
                    &mut externals,
                    &mut externals_capacity,
                    external,
                )?;
                self.lower_type_opt(self.type_child(child)?, self.span(child)?)?
            } else {
                positional = true;
                self.lower_type(child)?
            };
            push(self.meter, &mut payload, &mut payload_capacity, ty)?;
        }
        if positional && !labels.is_empty() {
            self.error(
                "mixed-payload-labels",
                self.span(variant)?,
                format_args!(
                    "`{}` mixes positional and labeled payloads: label every value or none",
                    name.text
                ),
            )?;
            labels.clear();
            externals.clear();
        }
        self.check_external_names(&labels.iter().zip(&externals))?;
        self.meter.nodes(1)?;
        Ok(Variant {
            name,
            payload,
            labels,
            externals,
        })
    }

    fn params_of(&mut self, node: NodeId) -> Result<Vec<Param>, CompilerError> {
        match self.node_of(node, N::ParamList)? {
            Some(list) => self.fn_params(list),
            None => Ok(Vec::new()),
        }
    }

    fn requirement(&mut self, node: NodeId) -> Result<Requirement, CompilerError> {
        let name = self.item_name(node)?;
        let generics = self.generics(node)?;
        let params = self.params_of(node)?;
        // A body the parser refused is an error tree, not a return type.
        let return_type = if self.has(node, T::Arrow)? {
            self.type_child(node)?
                .map(|node| self.lower_type(node))
                .transpose()?
        } else {
            None
        };
        let uses = self.uses_of(node)?;
        let span = self.span(node)?;
        let docs = self.docs(node)?;
        self.meter.nodes(1)?;
        Ok(Requirement {
            docs,
            name,
            generics,
            params,
            return_type,
            uses,
            span,
        })
    }

    fn fn_params(&mut self, list: NodeId) -> Result<Vec<Param>, CompilerError> {
        Ok(self
            .walk_node(walk::Role::FunctionParams, list, self.span(list)?)?
            .function_params())
    }
}
