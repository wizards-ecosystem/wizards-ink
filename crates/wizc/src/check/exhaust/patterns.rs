use super::*;

pub(super) enum DPat {
    Wild,
    Ctor(DCtor, Vec<DPat>),
    Or(Vec<DPat>),
}

impl Clone for DPat {
    fn clone(&self) -> Self {
        match self {
            Self::Wild => return Self::Wild,
            Self::Ctor(ctor, fields) if fields.is_empty() => {
                return Self::Ctor(ctor.clone(), Vec::new());
            }
            Self::Or(alts) if alts.is_empty() => return Self::Or(Vec::new()),
            _ => {}
        }
        enum Step<'a> {
            Enter(&'a DPat),
            Ctor(&'a DCtor, usize),
            Or(usize),
        }
        let mut pending = vec![Step::Enter(self)];
        let mut values = Vec::new();
        while let Some(step) = pending.pop() {
            match step {
                Step::Enter(Self::Wild) => values.push(Self::Wild),
                Step::Enter(Self::Ctor(ctor, fields)) => {
                    pending.push(Step::Ctor(ctor, values.len()));
                    pending.extend(fields.iter().rev().map(Step::Enter));
                }
                Step::Enter(Self::Or(alts)) => {
                    pending.push(Step::Or(values.len()));
                    pending.extend(alts.iter().rev().map(Step::Enter));
                }
                Step::Ctor(ctor, start) => {
                    let fields = values.split_off(start);
                    values.push(Self::Ctor(ctor.clone(), fields));
                }
                Step::Or(start) => {
                    let alts = values.split_off(start);
                    values.push(Self::Or(alts));
                }
            }
        }
        values.pop().expect("a copied pattern")
    }
}

impl Drop for DPat {
    fn drop(&mut self) {
        let mut pending = match self {
            Self::Ctor(_, fields) | Self::Or(fields) => std::mem::take(fields),
            Self::Wild => return,
        };
        while let Some(mut pat) = pending.pop() {
            if let Self::Ctor(_, fields) | Self::Or(fields) = &mut pat {
                pending.append(fields);
            }
        }
    }
}

enum Normalize {
    Enter(PatId),
    Ctor {
        ctor: DCtor,
        arity: usize,
        fields: Vec<(u32, PatId)>,
        start: usize,
    },
    Or(usize),
}

impl Cx<'_> {
    pub(super) fn normalize(&self, pat: PatId) -> DPat {
        let mut pending = vec![Normalize::Enter(pat)];
        let mut values = Vec::new();
        while let Some(step) = pending.pop() {
            match step {
                Normalize::Enter(pat) => {
                    let (ctor, arity, fields) = match &self.ast.pat(pat).kind {
                        PatKind::Missing | PatKind::Wildcard(_) => {
                            values.push(DPat::Wild);
                            continue;
                        }
                        PatKind::LitInt(n) => (DCtor::Range(*n as i128, *n as i128), 0, Vec::new()),
                        PatKind::LitBool(b) => (DCtor::Bool(*b), 0, Vec::new()),
                        PatKind::LitStr(s) => (DCtor::Str(s.clone()), 0, Vec::new()),
                        PatKind::Range { lo, hi, inclusive } => (
                            DCtor::Range(*lo as i128, *hi as i128 - i128::from(!inclusive)),
                            0,
                            Vec::new(),
                        ),
                        PatKind::Tuple(elems) => (
                            DCtor::Product,
                            elems.len(),
                            elems
                                .iter()
                                .enumerate()
                                .map(|(index, pat)| (index as u32, *pat))
                                .collect(),
                        ),
                        PatKind::Or(alts) => {
                            pending.push(Normalize::Or(values.len()));
                            pending.extend(alts.iter().rev().copied().map(Normalize::Enter));
                            continue;
                        }
                        PatKind::Path { args, .. } => match self.pat_res.get(&pat) {
                            Some(PatRes::Binding(_)) | None => {
                                values.push(DPat::Wild);
                                continue;
                            }
                            Some(PatRes::Variant { enm, variant }) => {
                                let arity = self.world.enum_info(*enm).variants[*variant as usize]
                                    .1
                                    .len();
                                let fields = args
                                    .iter()
                                    .flat_map(|args| &args.args)
                                    .take(arity)
                                    .enumerate()
                                    .map(|(index, arg)| (index as u32, arg.pat))
                                    .collect();
                                (DCtor::Variant(*variant), arity, fields)
                            }
                            Some(PatRes::Struct { id, fields }) => (
                                DCtor::Product,
                                self.world.struct_info(*id).fields.len(),
                                fields.clone(),
                            ),
                        },
                    };
                    let children: Vec<PatId> = fields.iter().map(|(_, pat)| *pat).collect();
                    pending.push(Normalize::Ctor {
                        ctor,
                        arity,
                        fields,
                        start: values.len(),
                    });
                    pending.extend(children.into_iter().rev().map(Normalize::Enter));
                }
                Normalize::Ctor {
                    ctor,
                    arity,
                    fields,
                    start,
                } => {
                    let mut normalized = vec![DPat::Wild; arity];
                    for ((index, _), value) in fields.into_iter().zip(values.drain(start..)) {
                        normalized[index as usize] = value;
                    }
                    values.push(DPat::Ctor(ctor, normalized));
                }
                Normalize::Or(start) => {
                    let alts = values.split_off(start);
                    values.push(DPat::Or(alts));
                }
            }
        }
        values.pop().expect("a normalized pattern")
    }
}

pub(super) fn marked(ast: &ast::Module, pat: PatId) -> bool {
    let mut pending = vec![pat];
    while let Some(pat) = pending.pop() {
        match &ast.pat(pat).kind {
            PatKind::Missing => return true,
            PatKind::Tuple(elems) | PatKind::Or(elems) => {
                pending.extend(elems.iter().rev().copied());
            }
            PatKind::Path { args, .. } => {
                pending.extend(
                    args.iter()
                        .flat_map(|args| args.args.iter().rev().map(|arg| arg.pat)),
                );
            }
            _ => {}
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::world::STD_MODULES;

    fn push(module: &mut ast::Module, kind: PatKind) -> PatId {
        let id = PatId(module.pats.len() as u32);
        module.pats.push(ast::Pat {
            kind,
            span: Span::new(0, 0),
        });
        id
    }

    #[test]
    fn nested_patterns_normalize_clone_and_drop_on_an_ordinary_stack() {
        std::thread::spawn(|| {
            let world = World::new();
            let mut ast = ast::Module::default();
            let mut pat_res = HashMap::new();
            let leaf = push(&mut ast, PatKind::LitBool(true));
            let mut pat = leaf;
            for index in 0..20_000 {
                let kind = match index % 3 {
                    0 => PatKind::Tuple(vec![pat]),
                    1 => PatKind::Or(vec![pat]),
                    _ => PatKind::Path {
                        segments: Vec::new(),
                        args: Some(ast::PatArgs {
                            args: vec![ast::PatArg { label: None, pat }],
                            has_rest: false,
                        }),
                    },
                };
                pat = push(&mut ast, kind);
                if index % 3 == 2 {
                    pat_res.insert(
                        pat,
                        PatRes::Variant {
                            enm: world.option,
                            variant: 0,
                        },
                    );
                }
            }
            assert!(!marked(&ast, pat));
            let cx = Cx {
                world: &world,
                module: ModuleId(STD_MODULES as u32),
                ast: &ast,
                pat_res: &pat_res,
            };
            let normalized = cx.normalize(pat);
            let copied = normalized.clone();
            let mut cursor = &copied;
            for index in (0..20_000).rev() {
                cursor = match (index % 3, cursor) {
                    (0, DPat::Ctor(DCtor::Product, fields))
                    | (2, DPat::Ctor(DCtor::Variant(0), fields))
                    | (1, DPat::Or(fields)) => {
                        assert_eq!(fields.len(), 1);
                        &fields[0]
                    }
                    _ => panic!("normalization changed a pattern constructor"),
                };
            }
            assert!(matches!(cursor, DPat::Ctor(DCtor::Bool(true), fields) if fields.is_empty()));
            ast.pats[leaf.0 as usize].kind = PatKind::Missing;
            assert!(marked(&ast, pat));
            let wildcard = push(&mut ast, PatKind::Wildcard(vec![leaf]));
            assert!(!marked(&ast, wildcard));
        })
        .join()
        .expect("pattern construction and lifecycle fit the ordinary stack");
    }

    #[test]
    fn variant_normalization_retains_declared_arity_and_ignores_extra_arguments() {
        let world = World::new();
        let mut ast = ast::Module::default();
        let mut pat_res = HashMap::new();
        let yes = push(&mut ast, PatKind::LitBool(true));
        let ignored = push(&mut ast, PatKind::LitInt(7));
        let mut patterns = Vec::new();
        for fields in [vec![], vec![yes], vec![yes, ignored]] {
            let pat = push(
                &mut ast,
                PatKind::Path {
                    segments: Vec::new(),
                    args: Some(ast::PatArgs {
                        args: fields
                            .into_iter()
                            .map(|pat| ast::PatArg { label: None, pat })
                            .collect(),
                        has_rest: false,
                    }),
                },
            );
            pat_res.insert(
                pat,
                PatRes::Variant {
                    enm: world.option,
                    variant: 0,
                },
            );
            patterns.push(pat);
        }
        let cx = Cx {
            world: &world,
            module: ModuleId(STD_MODULES as u32),
            ast: &ast,
            pat_res: &pat_res,
        };
        for (index, pat) in patterns.into_iter().enumerate() {
            let normalized = cx.normalize(pat);
            let DPat::Ctor(DCtor::Variant(0), fields) = &normalized else {
                panic!("the Some constructor is retained");
            };
            assert_eq!(fields.len(), 1);
            if index == 0 {
                assert!(matches!(fields[0], DPat::Wild));
            } else {
                assert!(
                    matches!(&fields[0], DPat::Ctor(DCtor::Bool(true), fields) if fields.is_empty())
                );
            }
        }
    }
}
