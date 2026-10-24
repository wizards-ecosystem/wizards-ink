use super::*;

impl Lowerer<'_, '_, '_> {
    /// Lowers the items under `root`, numbering them from `next_item`, and
    /// answers the next number.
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
            ) {
                continue;
            }
            let is_main = if kind == N::FnItem && !saw_main {
                let name = self.item_name(child)?;
                name.text.len() == 4 && scan::starts_with(self.meter, &name.text, "main")?
            } else {
                false
            };
            self.closure_owner = if is_main {
                saw_main = true;
                ItemId::Main
            } else {
                let owner = ItemId::Item(next_item);
                next_item = next_item
                    .checked_add(1)
                    .ok_or_else(|| self.meter.overflow_error())?;
                owner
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
                _ => unreachable!("only item nodes reach item lowering"),
            }
        }
        Ok(next_item)
    }

    fn interface_item(&mut self, node: NodeId) -> Result<(), CompilerError> {
        let is_pub = self.item_has_prefix(node, T::Pub)?;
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
        self.item(Item::Interface(InterfaceDef {
            docs,
            name,
            generics,
            requirements,
            is_pub,
            span,
        }))
    }

    fn requirement(&mut self, node: NodeId) -> Result<Requirement, CompilerError> {
        let name = self.item_name(node)?;
        let generics = self.generics(node)?;
        let params = match self.node_of(node, N::ParamList)? {
            Some(list) => self.fn_params(list)?,
            None => Vec::new(),
        };
        // A body the parser refused is an error tree, not a return type.
        let ret = if self.has(node, T::Arrow)? {
            self.type_child(node)?
                .map(|node| self.lower_type(node))
                .transpose()?
        } else {
            None
        };
        let uses = self
            .node_of(node, N::UsesClause)?
            .map(|clause| self.uses_clause(clause))
            .transpose()?;
        let span = self.span(node)?;
        let docs = self.docs(node)?;
        self.meter.nodes(1)?;
        Ok(Requirement {
            docs,
            name,
            generics,
            params,
            ret,
            uses,
            span,
        })
    }

    /// The conformance is one item and each of its functions another, so a
    /// function is reached by name and by dot like any other.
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
        self.item(Item::Conform(ConformDef {
            target,
            generics,
            interface,
            span,
        }))?;
        for function in self.nodes(node, |kind| kind == N::FnItem)? {
            self.meter.work(1)?;
            self.closure_owner = ItemId::Item(*next_item);
            *next_item = next_item
                .checked_add(1)
                .ok_or_else(|| self.meter.overflow_error())?;
            self.next_closure = 0;
            self.fn_item(function, Some(conformance))?;
        }
        Ok(())
    }

    fn import_item(&mut self, node: NodeId) -> Result<(), CompilerError> {
        self.meter.charge(crate::compiler_control::CompilerUsage {
            import_edges: 1,
            ..crate::compiler_control::CompilerUsage::default()
        })?;
        let binding_node = self.node_of(node, N::ImportBinding)?;
        let binding = if let Some(binding) = binding_node {
            if let Some(marker) = self.token_of(binding, T::As)? {
                self.find_token(binding, |token| {
                    token.span.start >= marker.span.end && token.kind.is_word()
                })?
                .map(|token| self.name(token))
                .transpose()?
            } else {
                None
            }
        } else {
            None
        };
        let declaration_end = self
            .token_of(node, T::Import)?
            .map(|token| token.span.end)
            .unwrap_or(self.span(node)?.start);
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
        self.item(Item::Import(Import {
            path,
            binding,
            span,
        }))
    }

    pub(super) fn generics(&mut self, node: NodeId) -> Result<Vec<GenericParam>, CompilerError> {
        let Some(list) = self.node_of(node, N::GenericParamList)? else {
            return Ok(Vec::new());
        };
        let mut result = Vec::new();
        let mut capacity = 0;
        for param in self.nodes(list, |kind| kind == N::GenericParam)? {
            self.meter.work(1)?;
            let Some(name) = self.first_ident(param)? else {
                continue;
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
                &mut result,
                &mut capacity,
                GenericParam { name, bounds },
            )?;
        }
        Ok(result)
    }

    fn struct_item(&mut self, node: NodeId) -> Result<(), CompilerError> {
        let is_pub = self.item_has_prefix(node, T::Pub)?;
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
        self.check_external_names(fields.iter().map(|field| (&field.name, &field.external)))?;
        let span = self.span(node)?;
        let docs = self.docs(node)?;
        let is_resource = self
            .item_declaration(node)?
            .is_some_and(|token| token.kind == T::Resource);
        let is_opaque = self.item_has_prefix(node, T::Opaque)?;
        self.meter.nodes(1)?;
        self.item(Item::Struct(StructDef {
            docs,
            is_resource,
            is_opaque,
            name,
            generics,
            fields,
            is_pub,
            span,
        }))
    }

    fn enum_item(&mut self, node: NodeId) -> Result<(), CompilerError> {
        let is_pub = self.item_has_prefix(node, T::Pub)?;
        let name = self.item_name(node)?;
        let generics = self.generics(node)?;
        let mut variants = Vec::new();
        let mut capacity = 0;
        for variant in self.nodes(node, |kind| kind == N::VariantDef)? {
            self.meter.work(1)?;
            let Some(name) = self.first_ident(variant)? else {
                continue;
            };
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
            self.check_external_names(labels.iter().zip(&externals))?;
            self.meter.nodes(1)?;
            push(
                self.meter,
                &mut variants,
                &mut capacity,
                Variant {
                    name,
                    payload,
                    labels,
                    externals,
                },
            )?;
        }
        let span = self.span(node)?;
        let docs = self.docs(node)?;
        let is_opaque = self.item_has_prefix(node, T::Opaque)?;
        self.meter.nodes(1)?;
        self.item(Item::Enum(EnumDef {
            docs,
            is_opaque,
            name,
            generics,
            variants,
            is_pub,
            span,
        }))
    }

    fn fn_item(&mut self, node: NodeId, conformance: Option<u32>) -> Result<(), CompilerError> {
        let is_pub = self.item_has_prefix(node, T::Pub)?;
        let name = self.item_name(node)?;
        let generics = self.generics(node)?;
        let params = match self.node_of(node, N::ParamList)? {
            Some(list) => self.fn_params(list)?,
            None => Vec::new(),
        };
        let ret_node = self.type_child(node)?;
        let ret = ret_node.map(|node| self.lower_type(node)).transpose()?;
        let uses = self
            .node_of(node, N::UsesClause)?
            .map(|clause| self.uses_clause(clause))
            .transpose()?;
        let sig_end = if let Some(ret) = ret_node {
            self.span(ret)?.end
        } else if let Some(params) = self.node_of(node, N::ParamList)? {
            self.span(params)?.end
        } else {
            name.span.end
        };
        let body = self.lower_expr_opt(self.node_of(node, N::Block)?, self.span(node)?)?;
        let span = self.span(node)?;
        let docs = self.docs(node)?;
        self.meter.nodes(1)?;
        self.item(Item::Fn(FnDef {
            site: self.closure_owner,
            docs,
            name,
            generics,
            params,
            ret,
            uses,
            sig_end,
            body,
            is_pub,
            span,
            conformance,
        }))
    }

    pub(super) fn uses_clause(&mut self, node: NodeId) -> Result<UsesClause, CompilerError> {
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

    fn effect_item(&mut self, node: NodeId) -> Result<(), CompilerError> {
        let is_pub = self.item_has_prefix(node, T::Pub)?;
        let Some(path) = self.node_of(node, N::EffectPath)? else {
            return Ok(());
        };
        let span = self.span(node)?;
        let path = self.idents(path)?;
        self.meter.nodes(1)?;
        self.item(Item::Effect(EffectDef { path, is_pub, span }))
    }

    fn fn_params(&mut self, list: NodeId) -> Result<Vec<Param>, CompilerError> {
        let mut params = Vec::new();
        let mut capacity = 0;
        for param in self.nodes(list, |kind| kind == N::Param)? {
            self.meter.work(1)?;
            let pattern = match self.pat_child(param)? {
                Some(pat) => self.lower_pat(pat)?,
                None => self.alloc_pat(PatKind::Missing, self.span(param)?)?,
            };
            let inout = self.has(param, T::Inout)?;
            let read = self.has(param, T::Ident)?;
            let ty = self.lower_type_opt(self.type_child(param)?, self.span(param)?)?;
            let default = self
                .expr_children(param)?
                .first()
                .map(|&expr| self.lower_expr(expr))
                .transpose()?;
            self.meter.nodes(1)?;
            push(
                self.meter,
                &mut params,
                &mut capacity,
                Param {
                    pattern,
                    inout,
                    read,
                    ty,
                    default,
                },
            )?;
        }
        Ok(params)
    }

    fn const_item(&mut self, node: NodeId) -> Result<(), CompilerError> {
        let is_pub = self.item_has_prefix(node, T::Pub)?;
        let name = self.item_name(node)?;
        let ty = self
            .type_child(node)?
            .map(|node| self.lower_type(node))
            .transpose()?;
        let value = self.lower_expr_opt(self.expr_after(node, T::Eq)?, self.span(node)?)?;
        let span = self.span(node)?;
        let docs = self.docs(node)?;
        self.meter.nodes(1)?;
        self.item(Item::Const(ConstDef {
            docs,
            name,
            ty,
            value,
            is_pub,
            span,
        }))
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
    fn check_external_names<'n>(
        &mut self,
        fields: impl Iterator<Item = (&'n Name, &'n Option<Name>)> + Clone,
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

    fn test_item(&mut self, node: NodeId) -> Result<(), CompilerError> {
        let span = self.span(node)?;
        let mut name = String::new();
        let mut capacity = 0;
        if let Some(string) = self.node_of(node, N::StringExpr)? {
            for part in self.string_parts(string)? {
                self.meter.work(1)?;
                match part {
                    StrPart::Text(text) => {
                        self.meter.append_text(&mut name, &mut capacity, &text)?
                    }
                    StrPart::Hole { .. } => self.error(
                        "test-name-hole",
                        self.span(string)?,
                        format_args!("test names are plain strings: no `{{}}` holes"),
                    )?,
                }
            }
        }
        let body = self.lower_expr_opt(self.node_of(node, N::Block)?, span)?;
        self.meter.nodes(1)?;
        self.item(Item::Test(TestDef { name, body, span }))
    }
}
