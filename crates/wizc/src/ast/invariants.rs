use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::span::Span;

use super::{
    Arg, Block, EnumDef, Expr, ExprId, ExprKind, ForeignClause, ForeignDef, ForeignMember,
    GenericParam, InterfaceDef, Item, ItemId, LoopKind, Module, Name, Param, Pat, PatId, PatKind,
    StmtKind, StructDef, TypeId, TypeRef, TypeRefKind, UsesClause,
};

struct ArenaCheck<'source> {
    source: &'source str,
    module: &'source Module,
    budget: &'source dyn Budget,
}

impl ArenaCheck<'_> {
    fn span(&self, span: Span) -> Result<bool, CompilerError> {
        self.budget.work(1)?;
        // Derived source follows the module's text and is checked against its own text where it is lowered.
        if let Some(derived) = self.module.derived
            && span.start >= derived.text.start
        {
            return Ok(span.start <= span.end && span.end <= derived.text.end);
        }
        Ok(crate::syntax::invariants::span(self.source, span))
    }

    fn name(&self, name: &Name) -> Result<bool, CompilerError> {
        self.span(name.span)
    }

    fn external(&self, external: Option<&Name>) -> Result<bool, CompilerError> {
        external.map_or(Ok(true), |external| self.name(external))
    }

    fn names(&self, names: &[Name]) -> Result<bool, CompilerError> {
        for name in names {
            if !self.name(name)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn expr_in_bounds(&self, id: ExprId) -> Result<bool, CompilerError> {
        self.budget.work(1)?;
        Ok((id.0 as usize) < self.module.exprs.len())
    }

    fn pat_in_bounds(&self, id: PatId) -> Result<bool, CompilerError> {
        self.budget.work(1)?;
        Ok((id.0 as usize) < self.module.pats.len())
    }

    fn type_in_bounds(&self, id: TypeId) -> Result<bool, CompilerError> {
        self.budget.work(1)?;
        Ok((id.0 as usize) < self.module.types.len())
    }

    fn types(&self, types: &[TypeId]) -> Result<bool, CompilerError> {
        for ty in types {
            if !self.type_in_bounds(*ty)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn generics(&self, generics: &[GenericParam]) -> Result<bool, CompilerError> {
        for generic in generics {
            if !self.name(&generic.name)? || !self.types(&generic.bounds)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn uses(&self, uses: Option<&UsesClause>) -> Result<bool, CompilerError> {
        if let Some(uses) = uses {
            if !self.span(uses.span)? {
                return Ok(false);
            }
            for effect in &uses.effects {
                if !self.span(effect.span)? || !self.names(&effect.segments)? {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    fn params(&self, params: &[Param]) -> Result<bool, CompilerError> {
        for param in params {
            if !self.pat_in_bounds(param.pat)? || !self.type_in_bounds(param.ty)? {
                return Ok(false);
            }
            if let Some(default) = param.default
                && !self.expr_in_bounds(default)?
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn optional_type(&self, ty: Option<TypeId>) -> Result<bool, CompilerError> {
        match ty {
            Some(ty) => self.type_in_bounds(ty),
            None => Ok(true),
        }
    }

    fn item(&self, item: &Item) -> Result<bool, CompilerError> {
        self.budget.work(1)?;
        Ok(match item {
            Item::Import(item) => {
                self.span(item.span)?
                    && self.names(&item.path)?
                    && match &item.binding {
                        Some(name) => self.name(name)?,
                        None => true,
                    }
            }
            Item::Struct(item) => self.struct_item(item)?,
            Item::Enum(item) => self.enum_item(item)?,
            Item::Fn(item) => {
                self.span(item.span)?
                    && self.name(&item.name)?
                    && self.generics(&item.generics)?
                    && self.params(&item.params)?
                    && self.optional_type(item.return_type)?
                    && self.uses(item.uses.as_ref())?
                    && self.expr_in_bounds(item.body)?
                    && self.span(Span::new(item.signature_end, item.signature_end))?
                    && item.conformance.is_none_or(|index| {
                        matches!(
                            self.module.items.get(index as usize),
                            Some(Item::Conform(_))
                        )
                    })
            }
            Item::Const(item) => {
                self.span(item.span)?
                    && self.name(&item.name)?
                    && self.optional_type(item.ty)?
                    && self.expr_in_bounds(item.value)?
            }
            Item::Test(item) => self.span(item.span)? && self.expr_in_bounds(item.body)?,
            Item::Effect(item) => self.span(item.span)? && self.names(&item.path)?,
            Item::Conform(item) => {
                self.span(item.span)?
                    && self.names(&item.target)?
                    && self.generics(&item.generics)?
                    && self.type_in_bounds(item.interface)?
            }
            Item::Interface(item) => self.interface_item(item)?,
            Item::Foreign(item) => self.foreign_item(item)?,
        })
    }

    fn struct_item(&self, item: &StructDef) -> Result<bool, CompilerError> {
        if !self.span(item.span)? || !self.name(&item.name)? || !self.generics(&item.generics)? {
            return Ok(false);
        }
        for field in &item.fields {
            if !self.name(&field.name)?
                || !self.type_in_bounds(field.ty)?
                || !self.external(field.external.as_ref())?
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn enum_item(&self, item: &EnumDef) -> Result<bool, CompilerError> {
        if !self.span(item.span)? || !self.name(&item.name)? || !self.generics(&item.generics)? {
            return Ok(false);
        }
        for variant in &item.variants {
            if !self.name(&variant.name)?
                || !self.types(&variant.payload)?
                || !self.names(&variant.labels)?
                || variant.externals.len() != variant.labels.len()
                || !(variant.labels.is_empty() || variant.labels.len() == variant.payload.len())
            {
                return Ok(false);
            }
            for external in &variant.externals {
                if !self.external(external.as_ref())? {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    fn foreign_item(&self, item: &ForeignDef) -> Result<bool, CompilerError> {
        if !self.span(item.span)? || !self.name(&item.name)? || !self.name(&item.origin)? {
            return Ok(false);
        }
        for clause in &item.clauses {
            if !self.foreign_clause(clause)? {
                return Ok(false);
            }
        }
        for member in &item.members {
            if !self.foreign_member(member)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn foreign_clause(&self, clause: &ForeignClause) -> Result<bool, CompilerError> {
        if !self.span(clause.span)? || !self.name(&clause.key)? {
            return Ok(false);
        }
        for word in &clause.words {
            if !self.span(word.span)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn foreign_member(&self, member: &ForeignMember) -> Result<bool, CompilerError> {
        if !self.span(member.span)?
            || !self.name(&member.name)?
            || !self.params(&member.params)?
            || !self.optional_type(member.return_type)?
            || !self.uses(member.uses.as_ref())?
        {
            return Ok(false);
        }
        for clause in &member.clauses {
            if !self.foreign_clause(clause)? {
                return Ok(false);
            }
        }
        for method in &member.methods {
            if !self.foreign_member(method)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn interface_item(&self, item: &InterfaceDef) -> Result<bool, CompilerError> {
        if !self.span(item.span)? || !self.name(&item.name)? || !self.generics(&item.generics)? {
            return Ok(false);
        }
        for requirement in &item.requirements {
            if !self.span(requirement.span)?
                || !self.name(&requirement.name)?
                || !self.generics(&requirement.generics)?
                || !self.params(&requirement.params)?
                || !self.optional_type(requirement.return_type)?
                || !self.uses(requirement.uses.as_ref())?
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn pattern_expression_bounds(&self) -> Result<Vec<Option<u32>>, CompilerError> {
        let mut bounds: Vec<Option<u32>> = Vec::new();
        crate::compiler_control::materialize::reserve_vec(
            self.budget,
            &mut bounds,
            &mut 0,
            self.module.pats.len(),
        )?;
        for pat in &self.module.pats {
            self.budget.work(1)?;
            let mut latest = None;
            let mut include = |child: PatId| -> Result<(), CompilerError> {
                self.budget.lookup(4)?;
                latest = latest.max(bounds[child.0 as usize]);
                Ok(())
            };
            match &pat.kind {
                PatKind::Wildcard(children) | PatKind::Tuple(children) | PatKind::Or(children) => {
                    for &child in children {
                        include(child)?;
                    }
                }
                PatKind::Path {
                    args: Some(args), ..
                } => {
                    for child in &args.args {
                        include(child.pat)?;
                    }
                }
                PatKind::Missing(children) => {
                    for child in children {
                        self.budget.work(1)?;
                        latest = latest.max(Some(child.0));
                    }
                }
                _ => {}
            }
            self.budget.nodes(1)?;
            bounds.push(latest);
        }
        Ok(bounds)
    }

    fn pattern_before(
        &self,
        bounds: &[Option<u32>],
        pat: PatId,
        parent: usize,
    ) -> Result<bool, CompilerError> {
        self.budget.lookup(4)?;
        Ok(bounds
            .get(pat.0 as usize)
            .is_some_and(|latest| latest.is_none_or(|child| (child as usize) < parent)))
    }

    fn expression(
        &self,
        index: usize,
        expr: &Expr,
        pattern_bounds: &[Option<u32>],
    ) -> Result<bool, CompilerError> {
        if !self.span(expr.span)? {
            return Ok(false);
        }
        if !self
            .module
            .expression_children_valid_in(self.budget, ExprId(index as u32))?
        {
            return Ok(false);
        }
        Ok(match &expr.kind {
            ExprKind::Field { name, .. } => self.name(name)?,
            ExprKind::Call {
                type_args, args, ..
            }
            | ExprKind::MethodCall {
                type_args, args, ..
            } => self.call(&expr.kind, type_args, args)?,
            ExprKind::Match { arms, .. } => {
                for arm in arms {
                    if !self.pattern_before(pattern_bounds, arm.pat, index)? {
                        return Ok(false);
                    }
                }
                true
            }
            ExprKind::Closure {
                params,
                return_type,
                ..
            } => {
                for param in params {
                    if !self.pattern_before(pattern_bounds, param.pat, index)?
                        || !self.optional_type(param.ty)?
                    {
                        return Ok(false);
                    }
                }
                self.optional_type(*return_type)?
                    && self.module.closure_ids.contains_key(&ExprId(index as u32))
            }
            ExprKind::Block(block) => self.statements(block, index, pattern_bounds)?,
            ExprKind::Missing(_)
            | ExprKind::Hole
            | ExprKind::Break
            | ExprKind::Continue
            | ExprKind::Return(_)
            | ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Bool(_)
            | ExprKind::Str(_)
            | ExprKind::Name(_)
            | ExprKind::Index { .. }
            | ExprKind::Range { .. }
            | ExprKind::Unary { .. }
            | ExprKind::Binary { .. }
            | ExprKind::Chain { .. }
            | ExprKind::If { .. }
            | ExprKind::Try(_)
            | ExprKind::Spawn(_)
            | ExprKind::Scope { .. }
            | ExprKind::Supervise { .. }
            | ExprKind::List(_)
            | ExprKind::MapLit(_)
            | ExprKind::Tuple(_) => true,
        })
    }

    fn call(
        &self,
        kind: &ExprKind,
        type_args: &[TypeId],
        args: &[Arg],
    ) -> Result<bool, CompilerError> {
        if !self.types(type_args)? {
            return Ok(false);
        }
        for arg in args {
            if let Some(label) = &arg.label
                && !self.name(label)?
            {
                return Ok(false);
            }
        }
        if let ExprKind::MethodCall {
            name,
            access_span,
            open_paren_span,
            ..
        } = kind
        {
            if !self.name(name)? {
                return Ok(false);
            }
            for span in [access_span, open_paren_span].into_iter().flatten() {
                if !self.span(*span)? {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    fn statements(
        &self,
        block: &Block,
        index: usize,
        pattern_bounds: &[Option<u32>],
    ) -> Result<bool, CompilerError> {
        for statement in &block.statements {
            if !self.span(statement.span)? {
                return Ok(false);
            }
            match &statement.kind {
                StmtKind::RejectedFunction(function) => {
                    if !self.span(function.span)?
                        || !self.name(&function.name)?
                        || !self.generics(&function.generics)?
                        || !self.params(&function.params)?
                        || !self.optional_type(function.return_type)?
                        || !self.uses(function.uses.as_ref())?
                        || !self.span(Span::new(function.signature_end, function.signature_end))?
                    {
                        return Ok(false);
                    }
                    for param in &function.params {
                        if !self.pattern_before(pattern_bounds, param.pat, index)? {
                            return Ok(false);
                        }
                    }
                }
                StmtKind::Let { target, ty, .. } => {
                    if !self.pattern_before(pattern_bounds, *target, index)?
                        || !self.optional_type(*ty)?
                    {
                        return Ok(false);
                    }
                }
                StmtKind::Loop(LoopKind::Iter { pat, .. }) => {
                    if !self.pattern_before(pattern_bounds, *pat, index)? {
                        return Ok(false);
                    }
                }
                StmtKind::Assign { .. }
                | StmtKind::Expr(_)
                | StmtKind::Assert { .. }
                | StmtKind::Loop(LoopKind::While { .. } | LoopKind::Infinite { .. }) => {}
            }
        }
        Ok(true)
    }

    fn pattern(&self, index: usize, pat: &Pat) -> Result<bool, CompilerError> {
        if !self.span(pat.span)? {
            return Ok(false);
        }
        match &pat.kind {
            PatKind::Wildcard(children) | PatKind::Tuple(children) | PatKind::Or(children) => {
                for child in children {
                    if !self.pat_in_bounds(*child)? || child.0 as usize >= index {
                        return Ok(false);
                    }
                }
            }
            PatKind::Path { segments, args } => {
                if !self.names(segments)? {
                    return Ok(false);
                }
                if let Some(args) = args {
                    for arg in &args.args {
                        if !self.pat_in_bounds(arg.pat)? || arg.pat.0 as usize >= index {
                            return Ok(false);
                        }
                        if let Some(label) = &arg.label
                            && !self.name(label)?
                        {
                            return Ok(false);
                        }
                    }
                }
            }
            PatKind::Missing(children) => {
                for child in children {
                    if !self.expr_in_bounds(*child)? {
                        return Ok(false);
                    }
                }
            }
            PatKind::LitInt(_)
            | PatKind::LitBool(_)
            | PatKind::LitStr(_)
            | PatKind::Range { .. } => {}
        }
        Ok(true)
    }

    fn type_ref(&self, index: usize, ty: &TypeRef) -> Result<bool, CompilerError> {
        if !self.span(ty.span)? {
            return Ok(false);
        }
        let children = match &ty.kind {
            TypeRefKind::Missing => return Ok(true),
            TypeRefKind::Path { segments, args } => {
                if !self.names(segments)? {
                    return Ok(false);
                }
                args.as_slice()
            }
            TypeRefKind::Tuple(children) => children.as_slice(),
            TypeRefKind::Optional(child) => std::slice::from_ref(child),
            TypeRefKind::Fn {
                params,
                return_type,
                uses,
            } => {
                if !self.uses(uses.as_ref())? {
                    return Ok(false);
                }
                if let Some(return_type) = return_type
                    && (!self.type_in_bounds(*return_type)? || return_type.0 as usize >= index)
                {
                    return Ok(false);
                }
                params.as_slice()
            }
        };
        for child in children {
            if !self.type_in_bounds(*child)? || child.0 as usize >= index {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

pub(crate) fn check(
    source: &str,
    module: &Module,
    budget: &dyn Budget,
) -> Result<bool, CompilerError> {
    budget.work(1)?;
    let arena = ArenaCheck {
        source,
        module,
        budget,
    };
    for item in &module.items {
        if !arena.item(item)? {
            return Ok(false);
        }
    }
    for (index, pat) in module.pats.iter().enumerate() {
        if !arena.pattern(index, pat)? {
            return Ok(false);
        }
    }
    let pattern_bounds = arena.pattern_expression_bounds()?;
    for (index, expr) in module.exprs.iter().enumerate() {
        if !arena.expression(index, expr, &pattern_bounds)? {
            return Ok(false);
        }
    }
    for (index, ty) in module.types.iter().enumerate() {
        if !arena.type_ref(index, ty)? {
            return Ok(false);
        }
    }
    if module.closure_ids.len() != module.closure_exprs.len() {
        return Ok(false);
    }
    for (&expr, &id) in &module.closure_ids {
        budget.lookup(4)?;
        budget.lookup(9)?;
        if !arena.expr_in_bounds(expr)?
            || !matches!(module.exprs[expr.0 as usize].kind, ExprKind::Closure { .. })
            || module.closure_exprs.get(&id) != Some(&expr)
            || matches!(id.owner, ItemId::Item(index) if index as usize >= module.items.len())
        {
            return Ok(false);
        }
    }
    for marked in &module.cut_short {
        if !arena.expr_in_bounds(*marked)? {
            return Ok(false);
        }
    }
    budget.poll()?;
    Ok(true)
}

#[cfg(test)]
mod tests;
