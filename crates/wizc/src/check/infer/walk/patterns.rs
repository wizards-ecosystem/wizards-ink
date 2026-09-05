use super::super::patterns::{PatternInput, Shared};
use super::*;

pub(in super::super) struct StructPattern {
    pub(in super::super) pat: PatId,
    pub(in super::super) id: StructId,
    pub(in super::super) name: String,
    pub(in super::super) fields: Vec<(String, Ty)>,
    pub(in super::super) args: ast::PatArgs,
    pub(in super::super) shared: Shared,
    pub(in super::super) span: Span,
}

impl<'a> Walk<'a> {
    pub(in super::super) fn pattern(&mut self, pat: PatId, expected: Ty, shared: Shared) {
        self.next(move |checker, walk| {
            checker.pat_tys.push((pat, expected.clone()));
            let span = checker.ast.pat(pat).span;
            match checker.ast.pat(pat).kind.clone() {
                ast::PatKind::Missing => {}
                ast::PatKind::Wildcard(refused) => {
                    let slot = checker.reserve_hidden(expected.clone());
                    checker.insert_pat_res(pat, PatRes::Binding(slot));
                    for arg in refused {
                        checker.mark_pattern(arg, shared.as_deref().map(Vec::as_slice));
                    }
                }
                ast::PatKind::LitInt(_)
                | ast::PatKind::LitBool(_)
                | ast::PatKind::LitStr(_)
                | ast::PatKind::Range { .. } => {
                    checker.refutable_binder(span);
                    let (found, what) = match &checker.ast.pat(pat).kind {
                        ast::PatKind::LitInt(_) => (Ty::Int, "this pattern"),
                        ast::PatKind::LitBool(_) => (Ty::Bool, "this pattern"),
                        ast::PatKind::LitStr(_) => (Ty::Str, "this pattern"),
                        ast::PatKind::Range { .. } => (Ty::Int, "a range pattern"),
                        _ => unreachable!("literal pattern"),
                    };
                    checker.unify_at(&found, &expected, span, what);
                }
                ast::PatKind::Tuple(elems) => {
                    let shown = display(&checker.u.resolve(&expected), checker.world);
                    let types = match &mut checker.u.shallow(&expected) {
                        Ty::Tuple(parts) if parts.len() != elems.len() => {
                            checker.error(
                                "pattern-arity",
                                span,
                                format!(
                                    "this pattern takes {} apart, but `{shown}` has {}",
                                    plural(elems.len(), "piece"),
                                    parts.len()
                                ),
                            );
                            for (pat, ty) in elems.into_iter().zip(std::mem::take(parts)).rev() {
                                walk.pattern(pat, ty, shared.clone());
                            }
                            return;
                        }
                        Ty::Var(_) | Ty::Error | Ty::Tuple(_) | Ty::Never => {
                            let types = checker.u.fresh_many(elems.len());
                            checker.unify_at(
                                &Ty::Tuple(types.clone()),
                                &expected,
                                span,
                                "this tuple pattern",
                            );
                            types
                        }
                        _ => {
                            checker.error(
                                "pattern-type",
                                span,
                                format!(
                                    "`{shown}` is not a tuple, so it cannot be taken apart here"
                                ),
                            );
                            vec![Ty::Error; elems.len()]
                        }
                    };
                    for (pat, ty) in elems.into_iter().zip(types).rev() {
                        walk.pattern(pat, ty, shared.clone());
                    }
                }
                ast::PatKind::Or(alts) => {
                    checker.refutable_binder(span);
                    let mut alternatives = alts.into_iter();
                    if let Some(first) = alternatives.next() {
                        let before = checker.current_scope_bindings();
                        let first_ty = expected.clone();
                        walk.next(move |checker, walk| {
                            let after = checker.current_scope_bindings();
                            let shared = Some(std::rc::Rc::new(
                                after
                                    .into_iter()
                                    .filter(|binding| !before.contains(binding))
                                    .collect(),
                            ));
                            for pat in alternatives.rev() {
                                walk.pattern(pat, expected.clone(), shared.clone());
                            }
                        });
                        walk.pattern(first, first_ty, shared);
                    }
                }
                ast::PatKind::Path { segments, args } => {
                    checker.bind_path_pattern(
                        walk,
                        PatternInput { pat, shared },
                        &segments,
                        args.as_ref(),
                        &expected,
                        span,
                    );
                }
            }
        });
    }

    pub(in super::super) fn struct_pattern(&mut self, input: StructPattern) {
        self.struct_fields(input, 0, Vec::new(), HashSet::new());
    }

    fn struct_fields(
        &mut self,
        input: StructPattern,
        mut next: usize,
        mut mapping: Vec<(u32, PatId)>,
        mut covered: HashSet<usize>,
    ) {
        self.next(move |checker, walk| {
            while let Some(arg) = input.args.args.get(next) {
                next += 1;
                let field_name = match &arg.label {
                    Some(label) => label.text.clone(),
                    None => match &checker.ast.pat(arg.pat).kind {
                        ast::PatKind::Path {
                            segments,
                            args: None,
                        } if segments.len() == 1 => segments[0].text.clone(),
                        _ => {
                            checker.error(
                                "struct-pattern-field",
                                checker.ast.pat(arg.pat).span,
                                "struct patterns take `field` or `field: pattern`",
                            );
                            continue;
                        }
                    },
                };
                match input
                    .fields
                    .iter()
                    .position(|(name, _)| name == &field_name)
                {
                    Some(index) => {
                        if !covered.insert(index) {
                            checker.error(
                                "duplicate-field",
                                checker.ast.pat(arg.pat).span,
                                format!("field `{field_name}` matched twice"),
                            );
                            continue;
                        }
                        let pat = arg.pat;
                        let ty = input.fields[index].1.clone();
                        let shared = input.shared.clone();
                        mapping.push((index as u32, pat));
                        walk.struct_fields(input, next, mapping, covered);
                        walk.pattern(pat, ty, shared);
                        return;
                    }
                    None => checker.error(
                        "unknown-field",
                        checker.ast.pat(arg.pat).span,
                        format!("`{}` has no field `{field_name}`", input.name),
                    ),
                }
            }
            if !input.args.has_rest {
                let missing: Vec<_> = input
                    .fields
                    .iter()
                    .enumerate()
                    .filter(|(index, _)| !covered.contains(index))
                    .map(|(_, (name, _))| name.as_str())
                    .collect();
                if !missing.is_empty() {
                    checker.error(
                        "missing-fields",
                        input.span,
                        format!(
                            "pattern for `{}` is missing: {} — or add `..`",
                            input.name,
                            missing.join(", ")
                        ),
                    );
                }
            }
            checker.insert_pat_res(
                input.pat,
                PatRes::Struct {
                    id: input.id,
                    fields: mapping,
                },
            );
        });
    }
}
