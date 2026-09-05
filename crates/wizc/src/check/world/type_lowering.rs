use super::*;

enum Step {
    Enter(ast::TypeId),
    Finish(ast::TypeId, usize),
    Unit,
}

impl World {
    pub(super) fn lower_type_with(
        &self,
        scope: TypeLoweringScope<'_>,
        ty: ast::TypeId,
        diagnostics: &mut Vec<Diagnostic>,
        checks: &mut TypeCheckMode<'_>,
    ) -> Ty {
        let mut pending = vec![Step::Enter(ty)];
        let mut values = Vec::new();
        while let Some(step) = pending.pop() {
            match step {
                Step::Enter(id) => {
                    let type_ref = scope.module.ty(id);
                    match &type_ref.kind {
                        ast::TypeRefKind::Missing => values.push(Ty::Error),
                        ast::TypeRefKind::Tuple(elems) => {
                            pending.push(Step::Finish(id, values.len()));
                            pending.extend(elems.iter().rev().copied().map(Step::Enter));
                        }
                        ast::TypeRefKind::Optional(inner) => {
                            pending.push(Step::Finish(id, values.len()));
                            pending.push(Step::Enter(*inner));
                        }
                        ast::TypeRefKind::Fn { params, ret, uses } => {
                            if let Some(clause) = uses {
                                diagnostics.push(Diagnostic::error(
                                    "effect-in-type",
                                    clause.span,
                                    "a function type cannot carry an effect row yet — effect-typed \
                                     function values arrive with the capability runtime in v0.3",
                                ));
                            }
                            pending.push(Step::Finish(id, values.len()));
                            pending.push(ret.map_or(Step::Unit, Step::Enter));
                            pending.extend(params.iter().rev().copied().map(Step::Enter));
                        }
                        ast::TypeRefKind::Path { args, .. } => {
                            pending.push(Step::Finish(id, values.len()));
                            pending.extend(args.iter().rev().copied().map(Step::Enter));
                        }
                    }
                }
                Step::Finish(id, start) => {
                    let type_ref = scope.module.ty(id);
                    let value = match &type_ref.kind {
                        ast::TypeRefKind::Tuple(_) => Ty::Tuple(values.split_off(start)),
                        ast::TypeRefKind::Optional(_) => {
                            self.option_of(values.pop().expect("optional inner type"))
                        }
                        ast::TypeRefKind::Fn { .. } => {
                            let ret = values.pop().expect("function return type");
                            Ty::Fn(values.split_off(start), Box::new(ret))
                        }
                        ast::TypeRefKind::Path { segments, .. } => self.lower_path_type(
                            scope,
                            segments,
                            values.split_off(start),
                            type_ref.span,
                            diagnostics,
                            checks,
                        ),
                        ast::TypeRefKind::Missing => unreachable!("missing types finish on entry"),
                    };
                    values.push(value);
                }
                Step::Unit => values.push(Ty::unit()),
            }
        }
        assert_eq!(values.len(), 1);
        values.pop().expect("lowered type")
    }
}
