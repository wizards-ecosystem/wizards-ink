//! The nodes of the items the compiler builds, each placed at the name that caused it ([ADR-0229]).

use crate::ast::{
    Arg, Block, ConstDef, EffectPath, ExprKind, Field, FnDef, ForeignCall, Item, MatchArm,
    MatchSource, Module, Name, Param, PatArg, PatArgs, PatKind, Stmt, StmtKind, StrPart, StructDef,
    TypeId, TypeRefKind, UsesClause,
};
use crate::compiler_control::CompilerError;
use crate::db::phase::PhaseMeter;
use wizir::expr::BinOp;
use wizir::ids::{ExprId, ItemId, PatId};
use wizir::numeric::Exact;
use wizir::span::Span;

use super::super::Lowerer;
use super::super::build::push;

pub(super) struct Tree<'lowerer, 'source, 'meter, 'db> {
    lowerer: &'lowerer mut Lowerer<'source, 'meter, 'db>,
    at: Span,
    bound: u32,
    next_item: u32,
    scoped_capacity: u64,
    prelude_capacity: u64,
    calls_capacity: u64,
    wrappers_capacity: u64,
}

/// A generated function: its name and parameters, what it returns and reaches, and its body.
pub(super) struct Function {
    pub(super) name: Name,
    pub(super) params: Vec<Param>,
    pub(super) return_type: Option<TypeId>,
    pub(super) uses: Option<UsesClause>,
    pub(super) body: ExprId,
    pub(super) public: bool,
    pub(super) conformance: Option<u32>,
}

impl<'lowerer, 'source, 'meter, 'db> Tree<'lowerer, 'source, 'meter, 'db> {
    pub(super) fn new(
        lowerer: &'lowerer mut Lowerer<'source, 'meter, 'db>,
        next_item: u32,
    ) -> Self {
        Self {
            lowerer,
            at: Span::new(0, 0),
            bound: 0,
            next_item,
            scoped_capacity: 0,
            prelude_capacity: 0,
            calls_capacity: 0,
            wrappers_capacity: 0,
        }
    }

    pub(super) fn module(&self) -> &Module {
        &self.lowerer.module
    }

    pub(super) fn meter(&self) -> &'meter PhaseMeter<'db> {
        self.lowerer.meter
    }

    /// Places every node that follows at `at`, and starts a new count of the names a function binds.
    pub(super) fn place(&mut self, at: Span) {
        self.at = at;
        self.bound = 0;
    }

    /// A name no program can write: `#`, the role and the next ordinal of the function being built.
    pub(super) fn bind(&mut self, role: &str) -> Result<String, CompilerError> {
        self.bound = self
            .bound
            .checked_add(1)
            .ok_or_else(|| self.meter().overflow_error())?;
        self.meter()
            .format_text(format_args!("#{role}{}", self.bound))
    }

    pub(super) fn name(&self, text: &str) -> Result<Name, CompilerError> {
        self.meter().nodes(1)?;
        Ok(Name {
            text: self.meter().copy_text(text)?,
            span: self.at,
        })
    }

    fn names(&self, path: &[&str]) -> Result<Vec<Name>, CompilerError> {
        let mut names = Vec::new();
        let mut capacity = 0;
        for segment in path {
            push(self.meter(), &mut names, &mut capacity, self.name(segment)?)?;
        }
        Ok(names)
    }

    fn expr(&mut self, kind: ExprKind) -> Result<ExprId, CompilerError> {
        self.lowerer.alloc_expr(kind, self.at)
    }

    pub(super) fn next_expr(&self) -> Result<u32, CompilerError> {
        u32::try_from(self.module().exprs.len()).map_err(|_| self.meter().overflow_error())
    }

    pub(super) fn next_item_index(&self) -> Result<u32, CompilerError> {
        u32::try_from(self.module().items.len()).map_err(|_| self.meter().overflow_error())
    }

    /// A parameter or a name the function bound.
    pub(super) fn local(&mut self, text: &str) -> Result<ExprId, CompilerError> {
        let text = self.meter().copy_text(text)?;
        self.expr(ExprKind::Name(text))
    }

    /// A name that resolves in the module's scope: no local the function binds can stand for it.
    pub(super) fn scoped(&mut self, text: &str) -> Result<ExprId, CompilerError> {
        let id = self.local(text)?;
        let meter = self.lowerer.meter;
        push(
            meter,
            &mut self.lowerer.module.scoped,
            &mut self.scoped_capacity,
            id,
        )?;
        Ok(id)
    }

    /// A name that resolves in the prelude: neither a local nor a module item can stand for it.
    pub(super) fn prelude(&mut self, text: &str) -> Result<ExprId, CompilerError> {
        let id = self.scoped(text)?;
        let meter = self.lowerer.meter;
        push(
            meter,
            &mut self.lowerer.module.prelude,
            &mut self.prelude_capacity,
            id,
        )?;
        Ok(id)
    }

    /// A call of the prelude function or variant `name`.
    pub(super) fn call_prelude(
        &mut self,
        name: &str,
        args: Vec<Arg>,
    ) -> Result<ExprId, CompilerError> {
        let callee = self.prelude(name)?;
        self.call(callee, args)
    }

    /// `path` as a value: a scoped name, or a scoped module and the members after it.
    pub(super) fn path(&mut self, path: &[&str]) -> Result<ExprId, CompilerError> {
        let Some((first, rest)) = path.split_first() else {
            return Err(self.meter().stop_error(CompilerError::Invalidated));
        };
        let mut value = self.scoped(first)?;
        for segment in rest {
            let name = self.name(segment)?;
            value = self.expr(ExprKind::Field {
                base: value,
                name,
                optional: false,
            })?;
        }
        Ok(value)
    }

    /// A call of the item at `path`: through the module when the path is qualified.
    pub(super) fn call_path(
        &mut self,
        path: &[&str],
        args: Vec<Arg>,
    ) -> Result<ExprId, CompilerError> {
        match path.split_last() {
            Some((last, qualifier)) if !qualifier.is_empty() => {
                let base = self.path(qualifier)?;
                self.method(base, last, args)
            }
            _ => {
                let callee = self.path(path)?;
                self.call(callee, args)
            }
        }
    }

    pub(super) fn int(&mut self, value: u64) -> Result<ExprId, CompilerError> {
        self.expr(ExprKind::Int(Exact::new(false, u128::from(value))))
    }

    pub(super) fn boolean(&mut self, value: bool) -> Result<ExprId, CompilerError> {
        self.expr(ExprKind::Bool(value))
    }

    pub(super) fn text(&mut self, text: &str) -> Result<ExprId, CompilerError> {
        let text = self.meter().copy_text(text)?;
        self.expr(ExprKind::Str(vec![StrPart::Text(text)]))
    }

    pub(super) fn unit(&mut self) -> Result<ExprId, CompilerError> {
        self.expr(ExprKind::Tuple(Vec::new()))
    }

    pub(super) fn tuple(&mut self, items: Vec<ExprId>) -> Result<ExprId, CompilerError> {
        self.expr(ExprKind::Tuple(items))
    }

    pub(super) fn call(&mut self, callee: ExprId, args: Vec<Arg>) -> Result<ExprId, CompilerError> {
        self.expr(ExprKind::Call {
            callee,
            type_args: Vec::new(),
            args,
        })
    }

    /// A call of the boundary primitive `name` with its operands as one tuple, recorded as reaching `reach`.
    pub(super) fn primitive(
        &mut self,
        name: &str,
        operands: Vec<ExprId>,
        reach: Option<ForeignCall>,
    ) -> Result<ExprId, CompilerError> {
        let callee = self.prelude(name)?;
        let operands = self.tuple(operands)?;
        let call = self.call(callee, vec![Self::arg(operands)])?;
        if let Some(reach) = reach {
            let meter = self.lowerer.meter;
            meter.work(1)?;
            push(
                meter,
                &mut self.lowerer.module.foreign_calls,
                &mut self.calls_capacity,
                (call, reach),
            )?;
        }
        Ok(call)
    }

    pub(super) fn method(
        &mut self,
        base: ExprId,
        name: &str,
        args: Vec<Arg>,
    ) -> Result<ExprId, CompilerError> {
        let name = self.name(name)?;
        self.expr(ExprKind::MethodCall {
            base,
            name,
            type_args: Vec::new(),
            args,
            optional: false,
            access_span: None,
            open_paren_span: None,
        })
    }

    pub(super) fn field(&mut self, base: ExprId, name: &str) -> Result<ExprId, CompilerError> {
        let name = self.name(name)?;
        self.expr(ExprKind::Field {
            base,
            name,
            optional: false,
        })
    }

    pub(super) fn binary(
        &mut self,
        op: BinOp,
        lhs: ExprId,
        rhs: ExprId,
    ) -> Result<ExprId, CompilerError> {
        self.expr(ExprKind::Binary { op, lhs, rhs })
    }

    pub(super) fn attempt(&mut self, operand: ExprId) -> Result<ExprId, CompilerError> {
        self.expr(ExprKind::Try(operand))
    }

    pub(super) fn block(
        &mut self,
        statements: Vec<Stmt>,
        tail: Option<ExprId>,
    ) -> Result<ExprId, CompilerError> {
        self.meter().nodes(1)?;
        self.expr(ExprKind::Block(Block { statements, tail }))
    }

    /// `if condition { then } else { otherwise }`, each branch a block of its one value.
    pub(super) fn choose(
        &mut self,
        condition: ExprId,
        then: ExprId,
        otherwise: ExprId,
    ) -> Result<ExprId, CompilerError> {
        let then_branch = self.wrapped(then)?;
        let else_branch = self.wrapped(otherwise)?;
        self.expr(ExprKind::If {
            condition,
            then_branch,
            else_branch: Some(else_branch),
        })
    }

    /// `value` as a block: itself when it is one, else a block of it alone.
    pub(super) fn wrapped(&mut self, value: ExprId) -> Result<ExprId, CompilerError> {
        if matches!(self.module().expr(value).kind, ExprKind::Block(_)) {
            return Ok(value);
        }
        self.block(Vec::new(), Some(value))
    }

    pub(super) fn matching(
        &mut self,
        scrutinee: ExprId,
        arms: Vec<MatchArm>,
    ) -> Result<ExprId, CompilerError> {
        self.expr(ExprKind::Match {
            scrutinee,
            arms,
            source: MatchSource::Match,
        })
    }

    pub(super) fn arm(pat: PatId, body: ExprId) -> MatchArm {
        MatchArm {
            pat,
            guard: None,
            body,
        }
    }

    pub(super) fn let_(&self, target: PatId, ty: Option<TypeId>, value: ExprId) -> Stmt {
        Stmt {
            kind: StmtKind::Let {
                mutable: false,
                target,
                ty,
                value,
            },
            span: self.at,
        }
    }

    pub(super) fn assign(&self, target: ExprId, value: ExprId) -> Stmt {
        Stmt {
            kind: StmtKind::Assign {
                target,
                op: None,
                value,
            },
            span: self.at,
        }
    }

    pub(super) fn statement(&self, expr: ExprId) -> Stmt {
        Stmt {
            kind: StmtKind::Expr(expr),
            span: self.at,
        }
    }

    pub(super) fn arg(value: ExprId) -> Arg {
        Arg {
            label: None,
            value,
            by_ref: false,
            base: false,
        }
    }

    pub(super) fn lent(value: ExprId) -> Arg {
        Arg {
            by_ref: true,
            ..Self::arg(value)
        }
    }

    pub(super) fn labeled(&self, label: &str, value: ExprId) -> Result<Arg, CompilerError> {
        Ok(Arg {
            label: Some(self.name(label)?),
            ..Self::arg(value)
        })
    }

    fn pat(&mut self, kind: PatKind) -> Result<PatId, CompilerError> {
        self.lowerer.alloc_pat(kind, self.at)
    }

    pub(super) fn binder(&mut self, text: &str) -> Result<PatId, CompilerError> {
        let segments = vec![self.name(text)?];
        self.pat(PatKind::Path {
            segments,
            args: None,
        })
    }

    pub(super) fn wildcard(&mut self) -> Result<PatId, CompilerError> {
        self.pat(PatKind::Wildcard(Vec::new()))
    }

    pub(super) fn text_pat(&mut self, text: &str) -> Result<PatId, CompilerError> {
        let text = self.meter().copy_text(text)?;
        self.pat(PatKind::LitStr(text))
    }

    pub(super) fn tuple_pat(&mut self, items: Vec<PatId>) -> Result<PatId, CompilerError> {
        self.pat(PatKind::Tuple(items))
    }

    /// `Path(label: pat, ...)`, or `Path(pat, ...)` for an argument with no label.
    pub(super) fn constructor_pat(
        &mut self,
        path: &[&str],
        args: Vec<(Option<&str>, PatId)>,
    ) -> Result<PatId, CompilerError> {
        let segments = self.names(path)?;
        let mut labeled = Vec::new();
        let mut capacity = 0;
        for (label, pat) in args {
            let label = label.map(|label| self.name(label)).transpose()?;
            push(
                self.meter(),
                &mut labeled,
                &mut capacity,
                PatArg { label, pat },
            )?;
        }
        self.pat(PatKind::Path {
            segments,
            args: (!labeled.is_empty()).then_some(PatArgs {
                args: labeled,
                rest: false,
            }),
        })
    }

    fn ty(&mut self, kind: TypeRefKind) -> Result<TypeId, CompilerError> {
        self.lowerer.alloc_type(kind, self.at)
    }

    /// A `uses` clause of the effects named by `paths`, each written with `.` between its segments.
    pub(super) fn effects(&self, paths: &[String]) -> Result<UsesClause, CompilerError> {
        let mut effects = Vec::new();
        let mut capacity = 0;
        for path in paths {
            self.meter().work(1 + path.len() as u64)?;
            let segments: Vec<&str> = path.split('.').collect();
            let effect = EffectPath {
                segments: self.names(&segments)?,
                span: self.at,
            };
            push(self.meter(), &mut effects, &mut capacity, effect)?;
        }
        Ok(UsesClause {
            effects,
            span: self.at,
        })
    }

    pub(super) fn path_type(
        &mut self,
        path: &[&str],
        args: Vec<TypeId>,
    ) -> Result<TypeId, CompilerError> {
        let segments = self.names(path)?;
        self.ty(TypeRefKind::Path { segments, args })
    }

    pub(super) fn tuple_type(&mut self, items: Vec<TypeId>) -> Result<TypeId, CompilerError> {
        self.ty(TypeRefKind::Tuple(items))
    }

    /// `fn(params) -> result uses row`, of copies of written types; with no row it reaches nothing.
    pub(super) fn function_type(
        &mut self,
        params: &[TypeId],
        result: Option<TypeId>,
        uses: Option<&UsesClause>,
    ) -> Result<TypeId, CompilerError> {
        let params = self.copy_types(params)?;
        let return_type = result.map(|ty| self.copy_type(ty, false)).transpose()?;
        let uses = match uses {
            Some(uses) => self.copy_uses(uses)?,
            None => UsesClause {
                effects: Vec::new(),
                span: self.at,
            },
        };
        self.ty(TypeRefKind::Fn {
            params,
            return_type,
            uses: Some(uses),
        })
    }

    /// Where the wrappers of the next declaration begin: their first item and expression.
    pub(super) fn start_wrapper(&self) -> Result<(u32, u32), CompilerError> {
        Ok((self.next_item_index()?, self.next_expr()?))
    }

    /// Records the wrappers built since `start` as those of the declaration at item `declaration`.
    pub(super) fn finish_wrapper(
        &mut self,
        (items, exprs): (u32, u32),
        declaration: u32,
    ) -> Result<(), CompilerError> {
        let wrapper = crate::ast::Wrapper {
            items: (items, self.next_item_index()?),
            exprs: (exprs, self.next_expr()?),
            declaration,
        };
        let meter = self.lowerer.meter;
        push(
            meter,
            &mut self.lowerer.module.wrappers,
            &mut self.wrappers_capacity,
            wrapper,
        )
    }

    /// A copy of the written type `ty`; with `closed`, a function type that names no row reaches nothing.
    pub(super) fn copy_type(&mut self, ty: TypeId, closed: bool) -> Result<TypeId, CompilerError> {
        self.meter().work(1)?;
        let kind = self.module().ty(ty).kind.clone();
        let kind = match kind {
            TypeRefKind::Missing => TypeRefKind::Missing,
            TypeRefKind::Path { segments, args } => {
                let mut copied = Vec::new();
                let mut capacity = 0;
                for arg in args {
                    let arg = self.copy_type(arg, false)?;
                    push(self.meter(), &mut copied, &mut capacity, arg)?;
                }
                TypeRefKind::Path {
                    segments: self.placed(&segments)?,
                    args: copied,
                }
            }
            TypeRefKind::Tuple(items) => TypeRefKind::Tuple(self.copy_types(&items)?),
            TypeRefKind::Optional(inner) => TypeRefKind::Optional(self.copy_type(inner, false)?),
            TypeRefKind::Fn {
                params,
                return_type,
                uses,
            } => {
                let params = self.copy_types(&params)?;
                let return_type = return_type
                    .map(|ty| self.copy_type(ty, false))
                    .transpose()?;
                let uses = match uses {
                    Some(uses) => Some(self.copy_uses(&uses)?),
                    None if closed => Some(UsesClause {
                        effects: Vec::new(),
                        span: self.at,
                    }),
                    None => None,
                };
                TypeRefKind::Fn {
                    params,
                    return_type,
                    uses,
                }
            }
        };
        self.ty(kind)
    }

    fn copy_types(&mut self, types: &[TypeId]) -> Result<Vec<TypeId>, CompilerError> {
        let mut copied = Vec::new();
        let mut capacity = 0;
        for ty in types {
            let ty = self.copy_type(*ty, false)?;
            push(self.meter(), &mut copied, &mut capacity, ty)?;
        }
        Ok(copied)
    }

    fn placed(&self, names: &[Name]) -> Result<Vec<Name>, CompilerError> {
        let mut placed = Vec::new();
        let mut capacity = 0;
        for name in names {
            push(
                self.meter(),
                &mut placed,
                &mut capacity,
                self.name(&name.text)?,
            )?;
        }
        Ok(placed)
    }

    pub(super) fn copy_uses(&self, uses: &UsesClause) -> Result<UsesClause, CompilerError> {
        let mut effects = Vec::new();
        let mut capacity = 0;
        for effect in &uses.effects {
            let effect = EffectPath {
                segments: self.placed(&effect.segments)?,
                span: self.at,
            };
            push(self.meter(), &mut effects, &mut capacity, effect)?;
        }
        Ok(UsesClause {
            effects,
            span: self.at,
        })
    }

    fn site(&mut self) -> Result<ItemId, CompilerError> {
        let site = ItemId::Item(self.next_item);
        self.next_item = self
            .next_item
            .checked_add(1)
            .ok_or_else(|| self.meter().overflow_error())?;
        Ok(site)
    }

    fn item(&mut self, item: Item) -> Result<(), CompilerError> {
        self.site()?;
        self.meter().nodes(1)?;
        self.lowerer.push_item(item)
    }

    pub(super) fn structure(
        &mut self,
        name: &str,
        fields: Vec<(&str, TypeId)>,
        (public, opaque, resource): (bool, bool, bool),
    ) -> Result<(), CompilerError> {
        let mut built = Vec::new();
        let mut capacity = 0;
        for (field, ty) in fields {
            let field = Field {
                name: self.name(field)?,
                ty,
                external: None,
            };
            push(self.meter(), &mut built, &mut capacity, field)?;
        }
        let name = self.name(name)?;
        self.item(Item::Struct(StructDef {
            docs: String::new(),
            resource,
            opaque,
            name,
            generics: Vec::new(),
            fields: built,
            public,
            span: self.at,
        }))
    }

    pub(super) fn constant(
        &mut self,
        name: &str,
        value: ExprId,
        public: bool,
    ) -> Result<(), CompilerError> {
        let name = self.name(name)?;
        self.item(Item::Const(ConstDef {
            docs: String::new(),
            name,
            ty: None,
            value,
            public,
            span: self.at,
        }))
    }

    pub(super) fn param(
        &mut self,
        name: &str,
        ty: TypeId,
        (inout, read): (bool, bool),
    ) -> Result<Param, CompilerError> {
        Ok(Param {
            pat: self.binder(name)?,
            inout,
            read,
            transfer: false,
            ty,
            default: None,
        })
    }

    pub(super) fn function(&mut self, function: Function) -> Result<(), CompilerError> {
        let site = self.site()?;
        self.meter().nodes(1)?;
        self.lowerer.push_item(Item::Fn(FnDef {
            site,
            docs: String::new(),
            name: function.name,
            generics: Vec::new(),
            params: function.params,
            return_type: function.return_type,
            uses: function.uses,
            signature_end: self.at.end,
            body: function.body,
            public: function.public,
            span: self.at,
            conformance: function.conformance,
        }))
    }

    /// Pushes a `conform` block's head; its functions follow it and name its index.
    pub(super) fn conformance(
        &mut self,
        target: &[&str],
        generics: Vec<crate::ast::GenericParam>,
        interface: TypeId,
    ) -> Result<u32, CompilerError> {
        let index = self.next_item_index()?;
        let target = self.names(target)?;
        self.item(Item::Conform(crate::ast::ConformDef {
            target,
            generics,
            interface,
            span: self.at,
        }))?;
        Ok(index)
    }
}
