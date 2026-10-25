use super::*;
use crate::check::transaction::retire;
use crate::compiler_control::materialize::{append_text, text_eq};
use crate::numeric::{Exact, FloatKind, IntKind};
use super::obligations::Operator;

impl Checker<'_> {
    /// An integer literal takes the integer domain its context names, and is
    /// `Int` otherwise ([ADR-0157]).
    pub(super) fn int_literal(
        &mut self,
        value: Exact,
        expected: Option<&Ty>,
        span: Span,
    ) -> CheckResult<Ty> {
        let kind = match expected {
            Some(ty) => self.shallow(ty)?.int_kind(),
            None => None,
        }
        .unwrap_or(IntKind::I64);
        if !value.fits(kind) {
            self.error(
                "int-literal-range",
                span,
                format_args!(
                    "`{value}` does not fit in {}, which holds {} to {}",
                    kind.name(),
                    kind.min(),
                    kind.max()
                ),
            )?;
        }
        materialize::integer_type(self.budget, kind)
    }

    /// A float literal is `Float` unless its context is a raw IEEE domain.
    pub(super) fn float_literal(
        &mut self,
        value: ast::FloatLit,
        expected: Option<&Ty>,
        span: Span,
    ) -> CheckResult<Ty> {
        let raw = match expected {
            Some(ty) => match self.shallow(ty)? {
                Ty::Raw(kind) => Some(kind),
                _ => None,
            },
            None => None,
        };
        match raw {
            Some(FloatKind::F32) if value.single.is_none() => self.error(
                "float-literal-range",
                span,
                "this literal is outside what Float32 can hold (32-bit IEEE 754)",
            )?,
            _ => {}
        }
        match raw {
            Some(kind) => materialize::raw_type(self.budget, kind),
            None => materialize::float_type(self.budget),
        }
    }

    /// The type a numeric literal operand should take from its context: a
    /// fixed-width or raw domain. `Int` and `Float` are already the defaults.
    pub(super) fn literal_hint(&mut self, expected: Option<&Ty>) -> CheckResult<Option<Ty>> {
        let Some(ty) = expected else {
            return Ok(None);
        };
        match self.shallow(ty)? {
            Ty::Fixed(_) | Ty::Raw(_) => Ok(Some(self.copy_ty(ty)?)),
            _ => Ok(None),
        }
    }

    /// The open variables of a call's result that its expected type gives a
    /// fixed-width or raw domain: `Option<?T>` against `Option<Uint8>` gives
    /// `?T` the domain `Uint8`.
    pub(super) fn literal_var_hints(
        &mut self,
        result: &Ty,
        expected: Option<&Ty>,
    ) -> CheckResult<Vec<(u32, Ty)>> {
        let mut hints = Vec::new();
        let Some(expected) = expected else {
            return Ok(hints);
        };
        let mut pending = vec![(self.copy_ty(result)?, self.copy_ty(expected)?)];
        while let Some((result, expected)) = pending.pop() {
            self.budget.work(1)?;
            let result = self.shallow(&result)?;
            let expected = self.shallow(&expected)?;
            let pairs: Vec<(&Ty, &Ty)> = match (&result, &expected) {
                (Ty::Var(var), Ty::Fixed(_) | Ty::Raw(_)) => {
                    hints.push((*var, self.copy_ty(&expected)?));
                    continue;
                }
                (Ty::Enum(a, left), Ty::Enum(b, right)) if a == b => {
                    left.iter().zip(right).collect()
                }
                (Ty::Struct(a, left), Ty::Struct(b, right)) if a == b => {
                    left.iter().zip(right).collect()
                }
                (Ty::Tuple(left), Ty::Tuple(right)) if left.len() == right.len() => {
                    left.iter().zip(right).collect()
                }
                (Ty::List(left), Ty::List(right))
                | (Ty::Set(left), Ty::Set(right))
                | (Ty::Deque(left), Ty::Deque(right))
                | (Ty::Heap(left), Ty::Heap(right)) => vec![(&**left, &**right)],
                (Ty::Map(lk, lv), Ty::Map(rk, rv)) => vec![(&**lk, &**rk), (&**lv, &**rv)],
                _ => continue,
            };
            for (left, right) in pairs {
                pending.push((self.copy_ty(left)?, self.copy_ty(right)?));
            }
        }
        Ok(hints)
    }

    /// A numeric literal argument whose parameter is still an open variable
    /// takes the domain the call's expected type gave that variable.
    pub(super) fn literal_from_hints(
        &mut self,
        hints: &[(u32, Ty)],
        parameter: &Ty,
        value: ExprId,
    ) -> CheckResult<()> {
        if hints.is_empty() || !walk::numeric_literal(&self.ast.expr(value).kind) {
            return Ok(());
        }
        let Ty::Var(var) = self.shallow(parameter)? else {
            return Ok(());
        };
        if let Some((_, hint)) = hints.iter().find(|(open, _)| *open == var) {
            self.unify_at(parameter, hint, self.ast.expr(value).span, "this value")?;
        }
        Ok(())
    }

    /// A numeric literal or a list of them, typed with its literal positions
    /// open: `[1, 2]` is `List<?T>`.
    pub(super) fn literal_shape(&mut self, expr: ExprId) -> CheckResult<Option<Ty>> {
        let kind = &self.ast.expr(expr).kind;
        if walk::numeric_literal(kind) {
            return Ok(Some(self.fresh()?));
        }
        let ExprKind::List(elements) = kind else {
            return Ok(None);
        };
        if elements.is_empty() {
            return Ok(None);
        }
        for element in elements {
            self.budget.work(1)?;
            if !walk::numeric_literal(&self.ast.expr(*element).kind) {
                return Ok(None);
            }
        }
        let element = self.fresh()?;
        Ok(Some(self.list_of(element)?))
    }

    /// Whether a type mentions a fixed-width or raw domain, whose literals
    /// need it as context.
    pub(super) fn names_numeric_domain(&self, ty: &Ty) -> CheckResult<bool> {
        let mut pending = vec![ty];
        while let Some(ty) = pending.pop() {
            self.budget.work(1)?;
            match ty {
                Ty::Fixed(_) | Ty::Raw(_) => return Ok(true),
                _ => pending.extend(ty.children()),
            }
        }
        Ok(false)
    }

    pub(super) fn binary_result(&mut self, op: BinOp, lhs_ty: &Ty, span: Span) -> CheckResult<Ty> {
        use BinOp::*;
        self.budget.work(1)?;
        let constructor: fn(&dyn Budget) -> CheckResult<Ty> = match op {
            Add | Sub | Mul | Div | Rem => {
                let operator = Operator::Arithmetic { plus: op == Add };
                match self.shallow(lhs_ty)? {
                    Ty::Int => materialize::int_type,
                    Ty::Float => materialize::float_type,
                    Ty::Fixed(kind) => return materialize::integer_type(self.budget, kind),
                    Ty::Raw(kind) => return materialize::raw_type(self.budget, kind),
                    Ty::Str if op == Add => {
                        self.error(
                            "no-string-plus",
                            span,
                            "`+` is numeric: combine strings with interpolation: \"{a}{b}\"",
                        )?;
                        materialize::error_type
                    }
                    Ty::Never => materialize::never_type,
                    Ty::Error => materialize::error_type,
                    Ty::Var(_) => return self.open_operand(lhs_ty, span, operator),
                    other => {
                        let shown =
                            display_prepaid_in(&self.resolve(&other)?, self.world, self.budget)?;
                        shown.retire_in(self.budget, |shown| {
                            self.refuse_operator(operator, &other, shown, span)
                        })?;
                        materialize::error_type
                    }
                }
            }
            BitAnd | BitOr | BitXor | Shl | Shr => match self.shallow(lhs_ty)? {
                Ty::Int => materialize::int_type,
                Ty::Fixed(kind) => return materialize::integer_type(self.budget, kind),
                Ty::Never => materialize::never_type,
                Ty::Error => materialize::error_type,
                Ty::Var(_) => {
                    return self.open_operand(lhs_ty, span, Operator::Bitwise(op.spelling()));
                }
                other => {
                    let shown =
                        display_prepaid_in(&self.resolve(&other)?, self.world, self.budget)?;
                    shown.retire_in(self.budget, |shown| {
                        self.refuse_operator(Operator::Bitwise(op.spelling()), &other, shown, span)
                    })?;
                    materialize::error_type
                }
            },
            Eq | Ne => {
                self.require(lhs_ty, Trait::Eq, span, "`==` is structural equality")?;
                materialize::bool_type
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
                materialize::bool_type
            }
            And | Or | OrElse => unreachable!("short circuit operator continuation"),
        };
        constructor(self.budget)
    }

    /// An operator whose operand type is not known yet. When only a hole has
    /// given it that type, the result is the operand's own type and the
    /// operator's domain is checked once the hole settles; otherwise it is
    /// the ordinary unknown.
    pub(super) fn open_operand(
        &mut self,
        operand: &Ty,
        span: Span,
        operator: Operator,
    ) -> CheckResult<Ty> {
        if !self.hole_open(operand)? {
            self.error(
                "cannot-infer",
                span,
                "the operand types aren't known yet: add an annotation",
            )?;
            return materialize::error_type(self.budget);
        }
        self.push_operator_obligation(self.copy_ty(operand)?, span, operator)?;
        self.copy_ty(operand)
    }

    /// A use that needs a type only a hole has given so far: it is never
    /// reached, unless something later gives the type after all.
    pub(super) fn unreached(&mut self, ty: &Ty, span: Span) -> CheckResult<Ty> {
        self.push_unreached_obligation(
            self.copy_ty(ty)?,
            span,
            "the type here isn't known yet: add an annotation",
        )?;
        materialize::never_type(self.budget)
    }

    pub(super) fn refuse_unary(
        &mut self,
        operator: Operator,
        ty: &Ty,
        span: Span,
    ) -> CheckResult<Ty> {
        let shown = self.show(ty)?;
        shown.retire_in(self.budget, |shown| {
            self.refuse_operator(operator, ty, shown, span)
        })?;
        materialize::error_type(self.budget)
    }

    pub(super) fn refuse_operator(
        &mut self,
        operator: Operator,
        ty: &Ty,
        shown: &str,
        span: Span,
    ) -> CheckResult<()> {
        let (code, message) = operator.refusal(self.budget, ty, shown)?;
        self.error(code, span, message)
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
            return materialize::error_type(self.budget);
        }
        self.reported_type_size = true;
        self.error(
            "type-size-limit",
            span,
            format_text(self.budget, format_args!(
                "{what} is larger than Wizzy will infer: name the shape with a `struct` or an `enum`"
            ))?,
        )?;
        materialize::error_type(self.budget)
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
        let open = self.hole_open(&ty)?;
        let elem_ty = match (inout, &mut self.shallow(&ty)?) {
            // A loop over what only a hole produces never runs a pass.
            (_, Ty::Var(_)) if open => {
                self.push_unreached_obligation(
                    self.copy_ty(&ty)?,
                    span,
                    "what this loop iterates isn't known yet: add an annotation",
                )?;
                materialize::never_type(self.budget)?
            }
            (true, Ty::List(elem)) => elem.take(),
            (_, Ty::Never) => materialize::never_type(self.budget)?,
            (true, Ty::Error) => materialize::error_type(self.budget)?,
            (true, other) => {
                let shown = display_prepaid_in(&self.resolve(other)?, self.world, self.budget)?;
                shown.retire_in(self.budget, |shown| {
                    self.error(
                        "inout-for-list",
                        span,
                        format_text(
                            self.budget,
                            format_args!(
                                "mutating iteration needs a mutable List place, not {shown}"
                            ),
                        )?,
                    )
                })?;
                materialize::error_type(self.budget)?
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
            (false, Ty::Bytes) => {
                materialize::integer_type(self.budget, crate::numeric::IntKind::U8)?
            }
            (false, Ty::Struct(id, _)) if *id == self.world.range => {
                materialize::int_type(self.budget)?
            }
            (false, Ty::Error) => materialize::error_type(self.budget)?,
            (false, other) => {
                let shown = display_prepaid_in(&self.resolve(other)?, self.world, self.budget)?;
                shown.retire_in(self.budget, |shown| {
                    self.error(
                        "not-iterable",
                        span,
                        format_text(
                            self.budget,
                            format_args!(
                                "`for` iterates a List, Map, Set, Deque, Bytes, or Range, not {shown}"
                            ),
                        )?,
                    )
                })?;
                materialize::error_type(self.budget)?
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
        if !inout && self.recovery_boundary().is_none() {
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
            Resolved::MarkedLocal(mark, ty) => {
                self.insert_marked_name(expr, mark)?;
                Ok(ty)
            }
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
                                        "`{name}` is immutable: declare it with `var` to mutate it"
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
                    append_text(self.budget, &mut message, &mut capacity, ". Did you mean `")?;
                    append_text(self.budget, &mut message, &mut capacity, suggestion)?;
                    append_text(self.budget, &mut message, &mut capacity, "`?")?;
                }
                self.error("unknown-name", span, message)?;
                materialize::error_type(self.budget)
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
                        materialize::error_type(self.budget)?
                    }
                }
            }
            Ty::Never => materialize::never_type(self.budget)?,
            Ty::Error => materialize::error_type(self.budget)?,
            other => {
                let shown = display_prepaid_in(&self.resolve(&other)?, self.world, self.budget)?;
                shown.retire_in(self.budget, |shown| {
                    self.error(
                        "unknown-field",
                        name.span,
                        format_text(self.budget, format_args!("{shown} has no fields"))?,
                    )
                })?;
                materialize::error_type(self.budget)?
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

    pub(super) fn place_type_only(&mut self, expr: ExprId) -> CheckResult<Ty> {
        self.place_type_and_resource_ancestor(expr)
            .map(|(ty, _)| ty)
    }

    fn place_type_and_resource_ancestor(&mut self, mut expr: ExprId) -> CheckResult<(Ty, bool)> {
        self.budget.nodes(1)?;
        let mut pending = retire::admit(self.budget, 1, Vec::new)?;
        let mut capacity = 0;
        let result = (|| {
            let mut ty = loop {
                self.budget.work(1)?;
                match &self.ast.expr(expr).kind {
                    ExprKind::Name(name) => {
                        break match self.resolve_name(name)? {
                            Resolved::Value(_, ty) | Resolved::MarkedLocal(_, ty) => ty,
                            _ => materialize::error_type(self.budget)?,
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
                        pending.push(retire::admit_fixed(self.budget, || expr)?);
                        expr = *base;
                    }
                    _ => break materialize::error_type(self.budget)?,
                }
            };
            let mut resource_ancestor = false;
            while !pending.is_empty() {
                self.budget.work(2)?;
                let expr = pending.pop().expect("a pending inference step");
                let base = match self.shallow(&ty) {
                    Ok(base) => base,
                    Err(error) => return Err(retire::reject_owner(self.budget, ty, error)),
                };
                let projected = (|| {
                    self.budget.lookup(4)?;
                    resource_ancestor |= self.world.is_resource(&base);
                    match &self.ast.expr(expr).kind {
                        ExprKind::Field { name, .. } => match &base {
                            Ty::Struct(id, args) => {
                                match self.place_field_index(*id, &name.text)? {
                                    Some(index) => self.instantiate_ty(
                                        &self.world.struct_info(*id).fields[index].1,
                                        args,
                                    ),
                                    None => materialize::error_type(self.budget),
                                }
                            }
                            _ => materialize::error_type(self.budget),
                        },
                        ExprKind::Index { .. } => {
                            self.budget.lookup(4)?;
                            match crate::check::index_projection_in(
                                self.budget,
                                &base,
                                self.tables.index_kind.get(&expr).copied(),
                            )? {
                                Some((ty, _)) => Ok(ty),
                                None => materialize::error_type(self.budget),
                            }
                        }
                        _ => unreachable!("place projection"),
                    }
                })();
                let next = match projected {
                    Ok(next) => next,
                    Err(error) => {
                        let error = retire::reject_owner(self.budget, base, error);
                        return Err(retire::reject_owner(self.budget, ty, error));
                    }
                };
                retire::finish(self.budget, base, Ok(()))?;
                retire::finish(self.budget, ty, Ok(()))?;
                ty = next;
            }
            self.budget.poll()?;
            Ok((ty, resource_ancestor))
        })();
        match result {
            Ok(value) => {
                retire::finish(self.budget, pending, Ok(()))?;
                Ok(value)
            }
            Err(error) => Err(retire::reject_owner(self.budget, pending, error)),
        }
    }

    fn check_inout_resource_ancestor(&mut self, expr: ExprId) -> CheckResult<()> {
        self.budget.work(1)?;
        if !matches!(
            self.ast.expr(expr).kind,
            ExprKind::Field { .. } | ExprKind::Index { .. }
        ) {
            return Ok(());
        }
        let (ty, ancestor) = self.place_type_and_resource_ancestor(expr)?;
        let result = (|| {
            if !ancestor {
                return Ok(false);
            }
            let resolved = self.resolve(&ty)?;
            let linear =
                self.world
                    .is_linear_in(self.budget, self.module_id, &resolved, &self.param_bounds);
            retire::finish(self.budget, resolved, linear)
        })();
        if retire::finish(self.budget, ty, result)? {
            self.error(
                "resource-field",
                self.ast.expr(expr).span,
                "a declared resource is one linear leaf; its fields cannot be moved out separately",
            )?;
        }
        Ok(())
    }

    fn check_inout_resource_ancestors(
        &mut self,
        args: &[ast::Arg],
        receiver: Option<ExprId>,
    ) -> CheckResult<()> {
        if let Some(receiver) = receiver {
            self.check_inout_resource_ancestor(receiver)?;
        }
        for arg in args {
            self.budget.work(1)?;
            if arg.is_ref {
                self.check_inout_resource_ancestor(arg.value)?;
            }
        }
        Ok(())
    }

    pub(super) fn check_exclusivity(
        &mut self,
        args: &[ast::Arg],
        receiver: Option<ExprId>,
        span: Span,
    ) -> CheckResult<()> {
        self.check_inout_resource_ancestors(args, receiver)?;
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
