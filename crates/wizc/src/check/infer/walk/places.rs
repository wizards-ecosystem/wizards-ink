use super::*;

impl<'a> Walk<'a> {
    pub(in super::super) fn place(&mut self, expr: ExprId, need_mut: bool) {
        self.next(move |checker, walk| {
            let span = checker.ast.expr(expr).span;
            match checker.ast.expr(expr).kind.clone() {
                ExprKind::Name(name) => {
                    walk.result(checker.place_name(expr, &name, need_mut, span))
                }
                ExprKind::Field {
                    base,
                    name,
                    optional,
                } => {
                    if optional {
                        checker.error("optional-place", span, "`?.` paths cannot be mutated");
                    }
                    walk.next(move |checker, walk| {
                        let base_ty = walk.take();
                        let ty = checker.place_field(expr, base_ty, &name, span);
                        walk.result(ty);
                    });
                    walk.place(base, need_mut);
                }
                ExprKind::Index { base, index } => {
                    walk.next(move |checker, walk| {
                        walk.take();
                        let base_ty = checker.place_type_only(base);
                        walk.next(move |checker, walk| {
                            let ty = walk.take();
                            checker.audit.push((span, ty.clone()));
                            walk.result(ty);
                        });
                        walk.index(checker, expr, base_ty, index, true, span);
                    });
                    walk.place(base, need_mut);
                }
                _ => {
                    checker.error(
                        "invalid-place",
                        span,
                        "expected a variable, field path, or index",
                    );
                    walk.result(Ty::Error);
                }
            }
        });
    }

    pub(in super::super) fn assignment_target(&mut self, target: ExprId, compound: bool) {
        self.next(move |checker, walk| {
            let span = checker.ast.expr(target).span;
            walk.next(move |checker, walk| {
                let ty = walk.take();
                checker.expr_tys.push((target, ty.clone()));
                walk.result(ty);
            });
            match checker.ast.expr(target).kind.clone() {
                ExprKind::Name(_) => walk.place(target, true),
                ExprKind::Field { .. } | ExprKind::Index { .. } => {
                    walk.next(move |checker, _| {
                        if compound && matches!(checker.ast.expr(target).kind, ExprKind::Index { .. })
                            && checker.tables.index_kind.get(&target) == Some(&IndexKind::MapKey)
                        {
                            checker.error("map-compound", span, "map entries update with `m[k] = ...` — a compound read could find nothing");
                        }
                    });
                    walk.place(target, true);
                }
                ExprKind::Tuple(elems) => {
                    if compound { checker.error("tuple-compound", span, "compound assignment needs a single target"); }
                    let start = walk.values.len();
                    walk.next(move |_, walk| { let elems = walk.values.split_off(start); walk.result(Ty::Tuple(elems)); });
                    for elem in elems.into_iter().rev() { walk.assignment_target(elem, false); }
                }
                ExprKind::Missing => walk.result(Ty::Error),
                _ => {
                    checker.error("invalid-assign-target", span, "only a variable, a field path, an index, or a tuple of those can be assigned");
                    walk.result(Ty::Error);
                }
            }
        });
    }

    pub(super) fn index(
        &mut self,
        checker: &mut Checker<'a>,
        expr: ExprId,
        base_ty: Ty,
        index: ExprId,
        write: bool,
        span: Span,
    ) {
        let mut container = checker.u.shallow(&base_ty);
        match &mut container {
            Ty::List(_) => {
                self.next(move |checker, walk| {
                    let ty = walk.take();
                    if matches!(checker.u.shallow(&ty), Ty::Struct(id, _) if id == checker.world.range) {
                        checker.insert_index_kind(expr, IndexKind::ListSlice);
                        walk.result(container);
                    } else {
                        checker.unify_at(&ty, &Ty::Int, checker.ast.expr(index).span, "a list index");
                        checker.insert_index_kind(expr, IndexKind::ListIndex);
                        let Ty::List(elem) = &mut container else { unreachable!() };
                        walk.result(elem.take());
                    }
                });
                self.infer(index, None);
            }
            Ty::Map(key, value) => {
                let key = key.take();
                let value = value.take();
                self.next(move |checker, walk| {
                    walk.take();
                    checker.insert_index_kind(expr, IndexKind::MapKey);
                    walk.result(if write {
                        value
                    } else {
                        checker.world.option_of(value)
                    });
                });
                self.infer(index, Some(key));
            }
            Ty::Str => {
                self.next(move |checker, walk| {
                    let ty = walk.take();
                    let is_range = matches!(checker.u.shallow(&ty), Ty::Struct(id, _) if id == checker.world.range);
                    if write {
                        checker.error("no-string-position-write", span, "String positions are not assignable — named slices return values; build a replacement String and assign the whole variable");
                    } else if is_range {
                        checker.error("no-string-slice", span, "a bracket does not say whether its unit is code points or bytes — use `text.slice(range)` or `text.byte_slice(range)`");
                    } else {
                        checker.error("no-string-index", span, "strings aren't bracket-indexable — iterate `chars()` or use `s.slice(range)` / `s.byte_slice(range)`");
                    }
                    walk.result(Ty::Error);
                });
                self.infer(index, None);
            }
            Ty::Error | Ty::Never => self.result(Ty::Error),
            Ty::Var(_) => {
                checker.error(
                    "cannot-infer",
                    span,
                    "the type here isn't known yet — add an annotation",
                );
                self.result(Ty::Error);
            }
            other => {
                let shown = display(&checker.u.resolve(other), checker.world);
                checker.error("bad-index", span, format!("{shown} is not indexable"));
                self.result(Ty::Error);
            }
        }
    }
}
