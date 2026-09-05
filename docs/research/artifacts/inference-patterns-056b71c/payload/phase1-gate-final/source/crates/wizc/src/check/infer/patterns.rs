use super::*;

mod nominal;
#[cfg(test)]
mod tests;

type Shared = Option<std::rc::Rc<Vec<(String, u32)>>>;

struct PatternInput {
    pat: PatId,
    shared: Shared,
}

#[derive(Clone, Copy)]
enum Mode {
    Match,
    Binder { mutable: bool, is_param: bool },
}

impl Mode {
    fn flags(self) -> (bool, bool) {
        match self {
            Self::Match => (false, false),
            Self::Binder { mutable, is_param } => (mutable, is_param),
        }
    }
}

struct StructPattern {
    pat: PatId,
    id: StructId,
    name: String,
    fields: Vec<(String, Ty)>,
    args: ast::PatArgs,
    shared: Shared,
    span: Span,
}

enum Step {
    Pattern {
        pat: PatId,
        expected: Ty,
        shared: Shared,
    },
    Alternatives {
        before: Vec<(String, u32)>,
        alternatives: std::vec::IntoIter<PatId>,
        expected: Ty,
    },
    Fields {
        input: StructPattern,
        next: usize,
        mapping: Vec<(u32, PatId)>,
        covered: HashSet<usize>,
    },
}

struct Patterns<'c, 'a> {
    checker: &'c mut Checker<'a>,
    mode: Mode,
    pending: Vec<Step>,
}

impl<'c, 'a> Patterns<'c, 'a> {
    fn new(checker: &'c mut Checker<'a>, mode: Mode) -> Self {
        Self {
            checker,
            mode,
            pending: Vec::new(),
        }
    }

    fn bind(&mut self, pat: PatId, expected: &Ty, shared: Option<&[(String, u32)]>) {
        let shared = shared.map(|bindings| std::rc::Rc::new(bindings.to_vec()));
        self.pattern(pat, expected.clone(), shared);
        while self.step() {}
    }

    fn step(&mut self) -> bool {
        let Some(step) = self.pending.pop() else {
            return false;
        };
        #[cfg(feature = "stack-profile")]
        crate::stack_profile::sample("check.infer");
        match step {
            Step::Pattern {
                pat,
                expected,
                shared,
            } => self.check(pat, expected, shared),
            Step::Alternatives {
                before,
                alternatives,
                expected,
            } => {
                let after = self.current_scope_bindings();
                let shared = Some(std::rc::Rc::new(
                    after
                        .into_iter()
                        .filter(|binding| !before.contains(binding))
                        .collect(),
                ));
                for pat in alternatives.rev() {
                    self.pattern(pat, expected.clone(), shared.clone());
                }
            }
            Step::Fields {
                input,
                next,
                mapping,
                covered,
            } => self.struct_fields(input, next, mapping, covered),
        }
        true
    }

    fn pattern(&mut self, pat: PatId, expected: Ty, shared: Shared) {
        self.pending.push(Step::Pattern {
            pat,
            expected,
            shared,
        });
    }

    fn bind_binder(&mut self, pat: PatId, ty: &Ty, root: Option<u32>) {
        let direct_name = match &self.checker.ast.pat(pat).kind {
            ast::PatKind::Path {
                segments,
                args: None,
            } if segments.len() == 1
                && !segments[0]
                    .text
                    .chars()
                    .next()
                    .is_some_and(char::is_uppercase) =>
            {
                Some((segments[0].text.clone(), segments[0].span))
            }
            _ => None,
        };
        if let (Some(root), Some((name, span))) = (root, direct_name) {
            self.checker.pat_tys.push((pat, ty.clone()));
            self.checker.attach_param_name(root, &name, span);
            self.checker.insert_pat_res(pat, PatRes::Binding(root));
            return;
        }
        self.bind(pat, ty, None);
    }
    fn refutable_binder(&mut self, span: Span) {
        if matches!(self.mode, Mode::Binder { .. }) {
            self.checker.error(
                "refutable-binder",
                span,
                "this pattern can fail to match — binders accept only names, `_`, tuples, and structs",
            );
        }
    }

    /// Binds every name a pattern introduces, with nothing known about it.
    ///
    /// Used where the value's type is already marked: the pattern cannot be
    /// checked, but the names it writes are still in scope for the body, and
    /// a body full of `cannot find x` is a cascade rather than a diagnosis.
    fn mark_pattern(&mut self, pat: PatId, shared: Option<&[(String, u32)]>) {
        let mut pending = vec![pat];
        while let Some(pat) = pending.pop() {
            let span = self.checker.ast.pat(pat).span;
            match self.checker.ast.pat(pat).kind.clone() {
                ast::PatKind::Tuple(elems) => {
                    pending.extend(elems.into_iter().rev());
                }
                ast::PatKind::Path { segments, args } => {
                    match args {
                        Some(args) => {
                            pending.extend(args.args.iter().rev().map(|arg| arg.pat));
                        }
                        // A bare lowercase path is a binding; a qualified one names
                        // a variant, and binds nothing.
                        None if segments.len() == 1
                            && !segments[0]
                                .text
                                .chars()
                                .next()
                                .is_some_and(|c| c.is_ascii_uppercase()) =>
                        {
                            let name = segments[0].text.clone();
                            self.bind_name(pat, &name, &Ty::Error, shared, span);
                        }
                        None => {}
                    }
                }
                _ => {}
            }
        }
    }

    fn current_scope_bindings(&self) -> Vec<(String, u32)> {
        self.checker
            .body()
            .scopes
            .last()
            .cloned()
            .unwrap_or_default()
    }

    fn bind_name(
        &mut self,
        pat: PatId,
        name: &str,
        ty: &Ty,
        shared: Option<&[(String, u32)]>,
        span: Span,
    ) {
        match shared {
            Some(bindings) => match bindings.iter().find(|(n, _)| n == name) {
                Some((_, slot)) => {
                    let slot_ty = self.checker.body().locals[*slot as usize].ty.clone();
                    self.checker
                        .unify_at(ty, &slot_ty, span, "this or-pattern binding");
                    self.checker.insert_pat_res(pat, PatRes::Binding(*slot));
                }
                None => {
                    self.checker.error(
                        "or-pattern-bindings",
                        span,
                        format!("`{name}` is not bound by every alternative of this or-pattern"),
                    );
                }
            },
            None => {
                let (mutable, is_param) = self.mode.flags();
                let slot = self
                    .checker
                    .declare(name, mutable, is_param, ty.clone(), span);
                self.checker.insert_pat_res(pat, PatRes::Binding(slot));
            }
        }
    }

    fn check(&mut self, pat: PatId, expected: Ty, shared: Shared) {
        self.checker.pat_tys.push((pat, expected.clone()));
        let span = self.checker.ast.pat(pat).span;
        match self.checker.ast.pat(pat).kind.clone() {
            ast::PatKind::Missing => {}
            ast::PatKind::Wildcard(refused) => {
                let slot = self.checker.reserve_hidden(expected.clone());
                self.checker.insert_pat_res(pat, PatRes::Binding(slot));
                for arg in refused {
                    self.mark_pattern(arg, shared.as_deref().map(Vec::as_slice));
                }
            }
            ast::PatKind::LitInt(_)
            | ast::PatKind::LitBool(_)
            | ast::PatKind::LitStr(_)
            | ast::PatKind::Range { .. } => {
                self.refutable_binder(span);
                let (found, what) = match &self.checker.ast.pat(pat).kind {
                    ast::PatKind::LitInt(_) => (Ty::Int, "this pattern"),
                    ast::PatKind::LitBool(_) => (Ty::Bool, "this pattern"),
                    ast::PatKind::LitStr(_) => (Ty::Str, "this pattern"),
                    ast::PatKind::Range { .. } => (Ty::Int, "a range pattern"),
                    _ => unreachable!("literal pattern"),
                };
                self.checker.unify_at(&found, &expected, span, what);
            }
            ast::PatKind::Tuple(elems) => {
                let shown = display(&self.checker.u.resolve(&expected), self.checker.world);
                let types = match &mut self.checker.u.shallow(&expected) {
                    Ty::Tuple(parts) if parts.len() != elems.len() => {
                        self.checker.error(
                            "pattern-arity",
                            span,
                            format!(
                                "this pattern takes {} apart, but `{shown}` has {}",
                                plural(elems.len(), "piece"),
                                parts.len()
                            ),
                        );
                        for (pat, ty) in elems.into_iter().zip(std::mem::take(parts)).rev() {
                            self.pattern(pat, ty, shared.clone());
                        }
                        return;
                    }
                    Ty::Var(_) | Ty::Error | Ty::Tuple(_) | Ty::Never => {
                        let types = self.checker.u.fresh_many(elems.len());
                        self.checker.unify_at(
                            &Ty::Tuple(types.clone()),
                            &expected,
                            span,
                            "this tuple pattern",
                        );
                        types
                    }
                    _ => {
                        self.checker.error(
                            "pattern-type",
                            span,
                            format!("`{shown}` is not a tuple, so it cannot be taken apart here"),
                        );
                        vec![Ty::Error; elems.len()]
                    }
                };
                for (pat, ty) in elems.into_iter().zip(types).rev() {
                    self.pattern(pat, ty, shared.clone());
                }
            }
            ast::PatKind::Or(alts) => {
                self.refutable_binder(span);
                let mut alternatives = alts.into_iter();
                if let Some(first) = alternatives.next() {
                    self.pending.push(Step::Alternatives {
                        before: self.current_scope_bindings(),
                        alternatives,
                        expected: expected.clone(),
                    });
                    self.pattern(first, expected, shared);
                }
            }
            ast::PatKind::Path { segments, args } => {
                self.bind_path_pattern(
                    PatternInput { pat, shared },
                    &segments,
                    args.as_ref(),
                    &expected,
                    span,
                );
            }
        }
    }
    fn struct_pattern(&mut self, input: StructPattern) {
        self.pending.push(Step::Fields {
            input,
            next: 0,
            mapping: Vec::new(),
            covered: HashSet::new(),
        });
    }
    fn struct_fields(
        &mut self,
        input: StructPattern,
        mut next: usize,
        mut mapping: Vec<(u32, PatId)>,
        mut covered: HashSet<usize>,
    ) {
        while let Some(arg) = input.args.args.get(next) {
            next += 1;
            let field_name = match &arg.label {
                Some(label) => label.text.clone(),
                None => match &self.checker.ast.pat(arg.pat).kind {
                    ast::PatKind::Path {
                        segments,
                        args: None,
                    } if segments.len() == 1 => segments[0].text.clone(),
                    _ => {
                        self.checker.error(
                            "struct-pattern-field",
                            self.checker.ast.pat(arg.pat).span,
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
                        self.checker.error(
                            "duplicate-field",
                            self.checker.ast.pat(arg.pat).span,
                            format!("field `{field_name}` matched twice"),
                        );
                        continue;
                    }
                    let pat = arg.pat;
                    let ty = input.fields[index].1.clone();
                    let shared = input.shared.clone();
                    mapping.push((index as u32, pat));
                    self.pending.push(Step::Fields {
                        input,
                        next,
                        mapping,
                        covered,
                    });
                    self.pattern(pat, ty, shared);
                    return;
                }
                None => self.checker.error(
                    "unknown-field",
                    self.checker.ast.pat(arg.pat).span,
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
                self.checker.error(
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
        self.checker.insert_pat_res(
            input.pat,
            PatRes::Struct {
                id: input.id,
                fields: mapping,
            },
        );
    }
}

impl Checker<'_> {
    pub(super) fn bind_pattern(
        &mut self,
        pat: PatId,
        expected: &Ty,
        shared: Option<&[(String, u32)]>,
    ) {
        Patterns::new(self, Mode::Match).bind(pat, expected, shared);
    }

    pub(super) fn bind_binder_pattern(
        &mut self,
        pat: PatId,
        ty: &Ty,
        mutable: bool,
        is_param: bool,
        root: Option<u32>,
    ) {
        Patterns::new(self, Mode::Binder { mutable, is_param }).bind_binder(pat, ty, root);
    }

    #[cfg(test)]
    pub(super) fn mark_pattern(&mut self, pat: PatId, shared: Option<&[(String, u32)]>) {
        Patterns::new(self, Mode::Match).mark_pattern(pat, shared);
    }

    #[cfg(test)]
    pub(super) fn current_scope_bindings(&mut self) -> Vec<(String, u32)> {
        Patterns::new(self, Mode::Match).current_scope_bindings()
    }
}
