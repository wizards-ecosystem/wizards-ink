use super::*;
use crate::check::transaction::retire;

impl<'a> Walk<'a> {
    pub(in super::super) fn place(&mut self, expr: ExprId, need_mut: bool) -> CheckResult<()> {
        self.next(move |checker, walk| {
            let span = checker.ast.expr(expr).span;
            match materialize::copy_expr_kind(checker.budget, &checker.ast.expr(expr).kind)? {
                ExprKind::Name(name) => {
                    walk.result(checker.place_name(expr, &name, need_mut, span)?)?
                }
                ExprKind::Field {
                    base,
                    name,
                    optional,
                } => {
                    if optional {
                        checker.error("optional-place", span, "`?.` paths cannot be mutated")?;
                    }
                    walk.next(move |checker, walk| {
                        let base_ty = walk.take()?;
                        let ty = checker.place_field(expr, base_ty, &name, span)?;
                        walk.result(ty)?;

                        Ok(())
                    })?;
                    walk.place(base, need_mut)?;
                }
                ExprKind::Index { base, index } => {
                    walk.next(move |checker, walk| {
                        walk.take()?;
                        let base_ty = checker.place_type_only(base)?;
                        walk.next(move |checker, walk| {
                            let ty = walk.take()?;
                            checker.push_audit(span, checker.copy_ty(&ty)?)?;
                            walk.result(ty)?;

                            Ok(())
                        })?;
                        walk.index(checker, expr, base_ty, index, true, span)?;

                        Ok(())
                    })?;
                    walk.place(base, need_mut)?;
                }
                _ => {
                    checker.error(
                        "invalid-place",
                        span,
                        "expected a variable, field path, or index",
                    )?;
                    walk.result(materialize::error_type(walk.budget)?)?;
                }
            }

            Ok(())
        })?;

        Ok(())
    }

    pub(in super::super) fn assignment_target(
        &mut self,
        target: ExprId,
        compound: bool,
    ) -> CheckResult<()> {
        self.next(move |checker, walk| {
            let span = checker.ast.expr(target).span;
            walk.next(move |checker, walk| {
                let ty = walk.take()?;
                checker.push_expr_ty(target, checker.copy_ty(&ty)?)?;
                walk.result(ty)?;

Ok(())
})?;
            match materialize::copy_expr_kind(checker.budget, &checker.ast.expr(target).kind)? {
                ExprKind::Name(_) => walk.place(target, true)?,
                ExprKind::Field { .. } | ExprKind::Index { .. } => {
                    walk.next(move |checker, _| {
                        if compound && matches!(checker.ast.expr(target).kind, ExprKind::Index { .. })
                            && checker.tables.index_kind.get(&target) == Some(&IndexKind::MapKey)
                        {
                            checker.error("map-compound", span, "map entries update with `m[k] = ...`: a compound read could find nothing")?;
                        }

Ok(())
})?;
                    walk.place(target, true)?;
                }
                ExprKind::Tuple(elems) => {
                    if compound { checker.error("tuple-compound", span, "compound assignment needs a single target")?; }
                    let start = walk.values.len();
                    walk.next(move |checker, walk| { let elems = walk.take_many(start)?; walk.result(checker.tuple_type(elems)?)?;
Ok(())
})?;
                    for elem in elems.into_iter().rev() { walk.assignment_target(elem, false)?; }
                }
                ExprKind::Missing(_) => walk.infer(target, None)?,
                _ => {
                    checker.error("invalid-assign-target", span, "only a variable, a field path, an index, or a tuple of those can be assigned")?;
                    walk.result(materialize::error_type(walk.budget)?)?;
                }
            }

Ok(())
})?;

        Ok(())
    }

    pub(super) fn index(
        &mut self,
        checker: &mut Checker<'a>,
        expr: ExprId,
        base_ty: Ty,
        index: ExprId,
        write: bool,
        span: Span,
    ) -> CheckResult<()> {
        let open = checker.hole_open(&base_ty)?;
        let mut container = checker.shallow(&base_ty)?;
        match &mut container {
            Ty::List(_) | Ty::Bytes => {
                self.next(move |checker, walk| {
                    let ty = walk.take()?;
                    let budget = checker.budget;
                    let mut is_range = false;
                    let result = (|| {
                        let shallow = checker.shallow(&ty)?;
                        is_range =
                            matches!(&shallow, Ty::Struct(id, _) if *id == checker.world.range);
                        retire::finish(budget, shallow, Ok(()))
                    })();
                    if let Err(error) = result {
                        return retire::finish(budget, ty, Err(error));
                    }
                    if is_range {
                        retire::finish(budget, ty, Ok(()))?;
                        checker.insert_index_kind(expr, IndexKind::ListSlice)?;
                        walk.result(container)?;
                    } else {
                        let what = match container {
                            Ty::Bytes => "a byte index",
                            _ => "a list index",
                        };
                        let result = (|| {
                            let expected = materialize::int_type(budget)?;
                            let result = checker.unify_at(
                                &ty,
                                &expected,
                                checker.ast.expr(index).span,
                                what,
                            );
                            retire::finish(budget, expected, result)
                        })();
                        retire::finish(budget, ty, result)?;
                        checker.insert_index_kind(expr, IndexKind::ListIndex)?;
                        let element = match &mut container {
                            Ty::List(elem) => elem.take(),
                            _ => materialize::integer_type(budget, crate::numeric::IntKind::U8)?,
                        };
                        walk.result(element)?;
                    }

                    Ok(())
                })?;
                self.infer(index, None)?;
            }
            Ty::Map(key, value) => {
                let key = key.take();
                let value = value.take();
                self.next(move |checker, walk| {
                    walk.take()?;
                    checker.insert_index_kind(expr, IndexKind::MapKey)?;
                    walk.result(if write {
                        value
                    } else {
                        checker.option_of(value)?
                    })?;

                    Ok(())
                })?;
                self.infer(index, Some(key))?;
            }
            Ty::Str => {
                self.next(move |checker, walk| {
                    let ty = walk.take()?;
                    let is_range = matches!(checker.shallow(&ty)?, Ty::Struct(id, _) if id == checker.world.range);
                    if write {
                        checker.error("no-string-position-write", span, "String positions are not assignable: named slices return values; build a replacement String and assign the whole variable")?;
                    } else if is_range {
                        checker.error("no-string-slice", span, "a bracket does not say whether its unit is code points or bytes: use `text.slice(range)` or `text.byte_slice(range)`")?;
                    } else {
                        checker.error("no-string-index", span, "strings aren't bracket-indexable: iterate `chars()` or use `s.slice(range)` / `s.byte_slice(range)`")?;
                    }
                    walk.result(materialize::error_type(walk.budget)?)?;

Ok(())
})?;
                self.infer(index, None)?;
            }
            Ty::Never => self.result(materialize::never_type(self.budget)?)?,
            Ty::Error => self.result(materialize::error_type(self.budget)?)?,
            Ty::Var(_) if open => self.result(checker.unreached(&base_ty, span)?)?,
            Ty::Var(_) => {
                checker.error(
                    "cannot-infer",
                    span,
                    "the type here isn't known yet: add an annotation",
                )?;
                self.result(materialize::error_type(self.budget)?)?;
            }
            other => {
                let shown = checker.show(other)?;
                shown.retire_in(checker.budget, |shown| {
                    checker.error("bad-index", span, format_args!("{shown} is not indexable"))
                })?;
                self.result(materialize::error_type(self.budget)?)?;
            }
        }

        Ok(())
    }
}
