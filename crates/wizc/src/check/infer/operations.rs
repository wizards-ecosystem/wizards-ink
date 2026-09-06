use super::*;
use crate::compiler_control::materialize::{append_text, text_eq};

impl Checker<'_> {
    pub(super) fn binary_result(&mut self, op: BinOp, lhs_ty: &Ty, span: Span) -> CheckResult<Ty> {
        use BinOp::*;
        self.budget.work(1)?;
        let result = match op {
            Add | Sub | Mul | Div | Rem => {
                match self.shallow(lhs_ty)? {
                    Ty::Int => Ty::Int,
                    Ty::Float => Ty::Float,
                    Ty::Str if op == Add => {
                        self.error(
                            "no-string-plus",
                            span,
                            "`+` is numeric — combine strings with interpolation: \"{a}{b}\"",
                        )?;
                        Ty::Error
                    }
                    Ty::Error | Ty::Never => Ty::Error,
                    Ty::Var(_) => {
                        self.error(
                            "cannot-infer",
                            span,
                            "the operand types aren't known yet — add an annotation",
                        )?;
                        Ty::Error
                    }
                    other => {
                        let shown = display_in(&self.resolve(&other)?, self.world, self.budget)?;
                        // The mixing clause is only about mixing. On a `Result`
                        // it sent a reader looking for a numeric conversion,
                        // which is not the problem they have.
                        let aside = if matches!(other, Ty::Int | Ty::Float) {
                            " — Int and Float never mix implicitly"
                        } else {
                            ""
                        };
                        self.error(
                            "numeric-op",
                            span,
                            format_text(
                                self.budget,
                                format_args!(
                                    "arithmetic works on Int or Float, not {shown}{aside}"
                                ),
                            )?,
                        )?;
                        Ty::Error
                    }
                }
            }
            Eq | Ne => {
                self.require(lhs_ty, Trait::Eq, span, "`==` is structural equality")?;
                Ty::Bool
            }
            Lt | Le | Gt | Ge => {
                let written = match op {
                    Lt => "<",
                    Le => "<=",
                    Gt => ">",
                    _ => ">=",
                };
                self.require(
                    lhs_ty,
                    Trait::Ord,
                    span,
                    format_text(self.budget, format_args!("`{written}` needs a total order"))?,
                )?;
                Ty::Bool
            }
            And | Or | OrElse => unreachable!("short circuit operator continuation"),
        };
        materialize::scalar_type(self.budget, result)
    }

    /// A name is where an inferred type can double ([ADR-0121]); the refusal is
    /// a mark, so the rest of the function still checks.
    pub(super) fn bounded_binding_type(&mut self, ty: Ty, span: Span) -> CheckResult<Ty> {
        self.bounded_type(ty, span, "this name's type")
    }

    pub(super) fn bounded_type(&mut self, ty: Ty, span: Span, what: &str) -> CheckResult<Ty> {
        if !self.size_exceeds(&ty, MAX_TYPE_NODES)? {
            return Ok(ty);
        }
        if self.reported_type_size {
            return materialize::scalar_type(self.budget, Ty::Error);
        }
        self.reported_type_size = true;
        self.error(
            "type-size-limit",
            span,
            format_text(self.budget, format_args!(
                "{what} is larger than Wizzy will infer — name the shape with a `struct` or an `enum`"
            ))?,
        )?;
        materialize::scalar_type(self.budget, Ty::Error)
    }

    pub(super) fn begin_iteration(
        &mut self,
        inout: bool,
        pat: PatId,
        iterable: ExprId,
        body: ExprId,
        ty: Ty,
    ) -> CheckResult<Option<AccessPath>> {
        self.budget.work(1)?;
        let span = self.ast.expr(iterable).span;
        let elem_ty = match (inout, &mut self.shallow(&ty)?) {
            (true, Ty::List(elem)) => elem.take(),
            (true, Ty::Error | Ty::Never) => materialize::scalar_type(self.budget, Ty::Error)?,
            (true, other) => {
                let shown = display_in(&self.resolve(other)?, self.world, self.budget)?;
                self.error(
                    "inout-for-list",
                    span,
                    format_text(
                        self.budget,
                        format_args!("mutating iteration needs a mutable List place, not {shown}"),
                    )?,
                )?;
                materialize::scalar_type(self.budget, Ty::Error)?
            }
            (false, Ty::List(elem)) => elem.take(),
            (false, Ty::Map(k, v)) => {
                let mut elements = Vec::new();
                reserve_vec(self.budget, &mut elements, &mut 0, 2)?;
                self.budget.work(2)?;
                elements.push(k.take());
                elements.push(v.take());
                self.tuple_type(elements)?
            }
            (false, Ty::Set(elem) | Ty::Deque(elem)) => elem.take(),
            (false, Ty::Struct(id, _)) if *id == self.world.range => {
                materialize::scalar_type(self.budget, Ty::Int)?
            }
            (false, Ty::Error | Ty::Never) => materialize::scalar_type(self.budget, Ty::Error)?,
            (false, other) => {
                let shown = display_in(&self.resolve(other)?, self.world, self.budget)?;
                self.error(
                    "not-iterable",
                    span,
                    format_text(
                        self.budget,
                        format_args!(
                            "`for` iterates a List, Map, Set, Deque, or Range, not {shown}"
                        ),
                    )?,
                )?;
                materialize::scalar_type(self.budget, Ty::Error)?
            }
        };
        let plain_name = if inout {
            self.budget.work(1)?;
            match &self.ast.pat(pat).kind {
                ast::PatKind::Path {
                    segments,
                    args: None,
                } if segments.len() == 1 => {
                    let text = &segments[0].text;
                    if !text.is_empty() {
                        self.budget.work(1)?;
                        let width = match text.as_bytes()[0] {
                            0..=0x7f => 1,
                            0x80..=0xdf => 2,
                            0xe0..=0xef => 3,
                            _ => 4,
                        };
                        self.budget.work(width - 1)?;
                    }
                    let first = text.chars().next();
                    !first.is_some_and(char::is_uppercase)
                }
                _ => false,
            }
        } else {
            true
        };
        if !plain_name {
            self.error(
                        "inout-loop-pattern",
                        self.ast.pat(pat).span,
                        "a mutating iteration binder must be one plain name so each element has one place to write back to",
                    )?;
        }
        let held = if inout {
            Exclusivity::new(self.budget, self.ast, &self.tables).path(iterable)?
        } else {
            None
        };
        if !inout {
            let slot = self.reserve_hidden(self.resolve(&ty)?)?;
            self.tables.insert_in(
                |tables| &mut tables.iter_slots,
                iterable,
                slot,
                self.budget,
                &mut self.resources.tables,
                &self.table_storage.iter_slots,
            )?;
        }
        self.push_scope(self.ast.expr(body).span)?;
        self.bind_binder_pattern(pat, &elem_ty, inout, false, None)?;
        Ok(held)
    }

    pub(super) fn place_name(
        &mut self,
        expr: ExprId,
        name: &str,
        need_mut: bool,
        span: Span,
    ) -> CheckResult<Ty> {
        self.budget.work(1)?;
        match self.resolve_name(name)? {
            Resolved::Value(res, ty) => {
                self.insert_name_res(expr, res)?;
                if need_mut {
                    let how = match res {
                        NameRes::Local(slot) => {
                            if self.body().locals[slot as usize].assignable {
                                Mutability::Yes
                            } else {
                                Mutability::Declared
                            }
                        }
                        NameRes::Capture(idx) => self.body().captures[idx as usize].mutability,
                        _ => Mutability::Declared,
                    };
                    if how != Mutability::Yes {
                        // A closure that outlives the frame holds copies, so
                        // the write would land somewhere nobody can read
                        // ([spec/05](../../../../../docs/spec/05-functions.md)).
                        let (code, message) = match (res, how) {
                            (_, Mutability::Copied) => (
                                "escaping-capture",
                                format_text(
                                    self.budget,
                                    format_args!(
                                        "`{name}` is captured by value in an escaping closure"
                                    ),
                                )?,
                            ),
                            (NameRes::Const(_), _) => (
                                "immutable",
                                format_text(
                                    self.budget,
                                    format_args!("`{name}` is a constant and can never change"),
                                )?,
                            ),
                            (NameRes::Local(_) | NameRes::Capture(_), _) => (
                                "immutable",
                                format_text(
                                    self.budget,
                                    format_args!(
                                        "`{name}` is immutable — declare it with `var` to mutate it"
                                    ),
                                )?,
                            ),
                            _ => (
                                "immutable",
                                format_text(
                                    self.budget,
                                    format_args!("`{name}` is not a variable"),
                                )?,
                            ),
                        };
                        self.error(code, span, message)?;
                    }
                }
                self.push_audit(span, self.copy_ty(&ty)?)?;
                Ok(ty)
            }
            _ => {
                // The same help the reading side gives. A name misspelled
                // on the left of an `=` is the same mistake as one
                // misspelled on the right.
                let mut message = String::new();
                let mut capacity = 0;
                append_text(self.budget, &mut message, &mut capacity, "cannot find `")?;
                append_text(self.budget, &mut message, &mut capacity, name)?;
                append_text(self.budget, &mut message, &mut capacity, "`")?;
                if let Some(help) = absent_value_in(self.budget, name)? {
                    append_text(self.budget, &mut message, &mut capacity, help)?;
                } else if let Some(suggestion) = self.suggest(name)? {
                    let help =
                        format_text(self.budget, format_args!(" — did you mean `{suggestion}`?"))?;
                    append_text(self.budget, &mut message, &mut capacity, &help)?;
                }
                self.error("unknown-name", span, message)?;
                materialize::scalar_type(self.budget, Ty::Error)
            }
        }
    }

    pub(super) fn place_field(
        &mut self,
        expr: ExprId,
        base_ty: Ty,
        name: &ast::Name,
        span: Span,
    ) -> CheckResult<Ty> {
        self.budget.work(1)?;
        let field_ty = match self.shallow(&base_ty)? {
            Ty::Struct(id, ref args) => {
                let info = self.world.struct_info(id);
                match self.place_field_index(id, &name.text)? {
                    Some(idx) => {
                        self.insert_field_res(
                            expr,
                            u32::try_from(idx).map_err(|_| self.budget.overflow_error())?,
                        )?;
                        self.instantiate_ty(&info.fields[idx].1, args)?
                    }
                    None => {
                        let struct_name = &info.name;
                        self.error(
                            "unknown-field",
                            name.span,
                            format_text(
                                self.budget,
                                format_args!("`{struct_name}` has no field `{}`", name.text),
                            )?,
                        )?;
                        materialize::scalar_type(self.budget, Ty::Error)?
                    }
                }
            }
            Ty::Error | Ty::Never => materialize::scalar_type(self.budget, Ty::Error)?,
            other => {
                let shown = display_in(&self.resolve(&other)?, self.world, self.budget)?;
                self.error(
                    "unknown-field",
                    name.span,
                    format_text(self.budget, format_args!("{shown} has no fields"))?,
                )?;
                materialize::scalar_type(self.budget, Ty::Error)?
            }
        };
        self.push_audit(span, self.copy_ty(&field_ty)?)?;
        Ok(field_ty)
    }

    pub(super) fn place_path_contains_map(&self, mut expr: ExprId) -> CheckResult<bool> {
        loop {
            self.budget.work(1)?;
            self.budget.lookup(4)?;
            if self.tables.index_kind.get(&expr) == Some(&IndexKind::MapKey) {
                return Ok(true);
            }
            match self.ast.expr(expr).kind {
                ExprKind::Field { base, .. } | ExprKind::Index { base, .. } => expr = base,
                _ => return Ok(false),
            }
        }
    }

    fn place_field_index(&self, id: StructId, name: &str) -> CheckResult<Option<usize>> {
        for (index, (field, _)) in self.world.struct_info(id).fields.iter().enumerate() {
            self.budget.work(1)?;
            if text_eq(self.budget, field, name)? {
                return Ok(Some(index));
            }
        }
        Ok(None)
    }

    pub(super) fn place_type_only(&mut self, mut expr: ExprId) -> CheckResult<Ty> {
        let mut pending = Vec::new();
        let mut capacity = 0;
        let mut ty = loop {
            self.budget.work(1)?;
            match &self.ast.expr(expr).kind {
                ExprKind::Name(name) => {
                    break match self.resolve_name(name)? {
                        Resolved::Value(_, ty) => ty,
                        _ => materialize::scalar_type(self.budget, Ty::Error)?,
                    };
                }
                ExprKind::Field {
                    base,
                    optional: false,
                    ..
                }
                | ExprKind::Index { base, .. } => {
                    let required = pending
                        .len()
                        .checked_add(1)
                        .ok_or_else(|| self.budget.overflow_error())?;
                    reserve_vec(self.budget, &mut pending, &mut capacity, required)?;
                    self.budget.nodes(1)?;
                    pending.push(expr);
                    expr = *base;
                }
                _ => break materialize::scalar_type(self.budget, Ty::Error)?,
            }
        };
        while !pending.is_empty() {
            self.budget.work(1)?;
            let expr = pending.pop().expect("a pending inference step");
            ty = match &self.ast.expr(expr).kind {
                ExprKind::Field { name, .. } => match self.shallow(&ty)? {
                    Ty::Struct(id, ref args) => match self.place_field_index(id, &name.text)? {
                        Some(index) => {
                            self.instantiate_ty(&self.world.struct_info(id).fields[index].1, args)?
                        }
                        None => materialize::scalar_type(self.budget, Ty::Error)?,
                    },
                    _ => materialize::scalar_type(self.budget, Ty::Error)?,
                },
                ExprKind::Index { .. } => {
                    let base = self.shallow(&ty)?;
                    self.budget.lookup(4)?;
                    match crate::check::index_projection_in(
                        self.budget,
                        &base,
                        self.tables.index_kind.get(&expr).copied(),
                    )? {
                        Some((ty, _)) => ty,
                        None => materialize::scalar_type(self.budget, Ty::Error)?,
                    }
                }
                _ => unreachable!("place projection"),
            };
        }
        self.budget.poll()?;
        Ok(ty)
    }

    pub(super) fn check_exclusivity(
        &mut self,
        args: &[ast::Arg],
        receiver: Option<ExprId>,
        span: Span,
    ) -> CheckResult<()> {
        let diagnostics =
            Exclusivity::new(self.budget, self.ast, &self.tables).call(args, receiver, span)?;
        self.extend_diagnostics(diagnostics)
    }

    pub(super) fn check_iteration_access(
        &mut self,
        body: ExprId,
        held: &AccessPath,
    ) -> CheckResult<()> {
        let diagnostics =
            Exclusivity::new(self.budget, self.ast, &self.tables).iteration(body, held)?;
        self.extend_diagnostics(diagnostics)
    }
}
