use super::*;

impl ChannelShapes {
    pub(super) fn of(&self, ty: &Ty) -> ChannelFormula {
        let mut found = ChannelFormula::default();
        let mut pending = vec![ty];
        while let Some(ty) = pending.pop() {
            match ty {
                Ty::Chan(_) | Ty::Var(_) | Ty::Error => found.always = true,
                Ty::Param(index) => {
                    found.params.insert(*index);
                }
                Ty::List(inner)
                | Ty::Set(inner)
                | Ty::Deque(inner)
                | Ty::Heap(inner)
                | Ty::Task(inner) => pending.push(inner),
                Ty::Map(key, value) => pending.extend([key.as_ref(), value.as_ref()]),
                Ty::Tuple(parts) => pending.extend(parts),
                Ty::Struct(_, args) | Ty::Enum(_, args) => {
                    let formula = match ty {
                        Ty::Struct(id, _) => &self.structs[id.0 as usize],
                        Ty::Enum(id, _) => &self.enums[id.0 as usize],
                        _ => unreachable!(),
                    };
                    found.always |= formula.always;
                    for index in &formula.params {
                        match args.get(*index as usize) {
                            Some(ty) => pending.push(ty),
                            None => found.always = true,
                        }
                    }
                }
                Ty::Fn(..) | Ty::Never | Ty::Int | Ty::Float | Ty::Bool | Ty::Str => {}
            }
        }
        found
    }
}

impl Checker<'_> {
    pub(super) fn place(
        &self,
        module: ModuleId,
        mut expr: ExprId,
    ) -> Option<(EnvPlace, Vec<Projection>)> {
        let mut path = Vec::new();
        loop {
            match self.ast(module).expr(expr).kind {
                ExprKind::Name(_) => {
                    let root = match self.tables(module).name_res.get(&expr) {
                        Some(NameRes::Local(slot)) => EnvPlace::Local(*slot),
                        Some(NameRes::Capture(index)) => EnvPlace::Capture(*index),
                        _ => return None,
                    };
                    path.reverse();
                    return Some((root, path));
                }
                ExprKind::Field {
                    base,
                    optional: false,
                    ..
                } => {
                    path.push(Projection::Field(
                        *self.tables(module).field_res.get(&expr)?,
                    ));
                    expr = base;
                }
                ExprKind::Index { base, index } => {
                    match self.tables(module).index_kind.get(&expr) {
                        Some(IndexKind::ListIndex | IndexKind::MapKey) => {
                            path.push(Projection::Element(self.index_key(module, index)))
                        }
                        Some(IndexKind::ListSlice) | None => return None,
                    }
                    expr = base;
                }
                _ => return None,
            }
        }
    }

    pub(super) fn bind_pattern(
        &self,
        module: ModuleId,
        pat: PatId,
        value: ChannelValue,
        env: &mut Env,
        tick: u64,
    ) {
        let tables = self.tables(module);
        let ast = self.ast(module);
        let mut pending = vec![(pat, value)];
        while let Some((pat, value)) = pending.pop() {
            if let Some(PatRes::Binding(slot)) = tables.pat_res.get(&pat) {
                env.locals.insert(*slot, value);
                env.born.insert(*slot, tick);
                continue;
            }
            match &ast.pat(pat).kind {
                ast::PatKind::Tuple(parts) => {
                    pending.extend(parts.iter().enumerate().rev().map(|(index, part)| {
                        (*part, value.projected(&Projection::Field(index as u32)))
                    }))
                }
                ast::PatKind::Or(parts) => {
                    pending.extend(parts.iter().rev().map(|part| (*part, value.clone())))
                }
                ast::PatKind::Wildcard(parts) => pending.extend(
                    parts
                        .iter()
                        .rev()
                        .map(|part| (*part, ChannelValue::unknown())),
                ),
                ast::PatKind::Path {
                    args: Some(args), ..
                } => match tables.pat_res.get(&pat) {
                    Some(PatRes::Struct { fields, .. }) => {
                        pending.extend(fields.iter().rev().map(|(field, part)| {
                            (*part, value.projected(&Projection::Field(*field)))
                        }))
                    }
                    Some(PatRes::Variant { variant, .. }) => {
                        let value = value.projected(&Projection::Variant(*variant));
                        pending.extend(args.args.iter().enumerate().rev().map(|(index, arg)| {
                            (arg.pat, value.projected(&Projection::Field(index as u32)))
                        }));
                    }
                    _ => pending.extend(
                        args.args
                            .iter()
                            .rev()
                            .map(|arg| (arg.pat, ChannelValue::unknown())),
                    ),
                },
                _ => {}
            }
        }
    }
}

pub(super) fn ty_mentions_any_param(ty: &Ty, params: &[u32]) -> bool {
    let mut pending = vec![ty];
    while let Some(ty) = pending.pop() {
        match ty {
            Ty::Param(index) if params.contains(index) => return true,
            Ty::Tuple(parts) | Ty::Struct(_, parts) | Ty::Enum(_, parts) => pending.extend(parts),
            Ty::List(inner)
            | Ty::Set(inner)
            | Ty::Deque(inner)
            | Ty::Heap(inner)
            | Ty::Task(inner)
            | Ty::Chan(inner) => pending.push(inner),
            Ty::Map(key, value) => pending.extend([key.as_ref(), value.as_ref()]),
            Ty::Fn(arguments, result) => {
                pending.extend(arguments);
                pending.push(result);
            }
            _ => {}
        }
    }
    false
}

pub(super) fn bind_type_args(template: &Ty, actual: &Ty, found: &mut [Option<Ty>]) {
    let mut pending = vec![(template, actual)];
    while let Some((template, actual)) = pending.pop() {
        match (template, actual) {
            (Ty::Param(index), actual) => {
                let Some(slot) = found.get_mut(*index as usize) else {
                    continue;
                };
                match slot {
                    Some(previous) if previous != actual => *slot = Some(Ty::Error),
                    Some(_) => {}
                    None => *slot = Some(actual.clone()),
                }
            }
            (Ty::Tuple(left), Ty::Tuple(right)) | (Ty::Fn(left, _), Ty::Fn(right, _)) => {
                if let (Ty::Fn(_, left), Ty::Fn(_, right)) = (template, actual) {
                    pending.push((left, right));
                }
                pending.extend(left.iter().zip(right).rev());
            }
            (Ty::List(left), Ty::List(right))
            | (Ty::Set(left), Ty::Set(right))
            | (Ty::Deque(left), Ty::Deque(right))
            | (Ty::Heap(left), Ty::Heap(right))
            | (Ty::Task(left), Ty::Task(right))
            | (Ty::Chan(left), Ty::Chan(right)) => pending.push((left, right)),
            (Ty::Map(left_key, left_value), Ty::Map(right_key, right_value)) => {
                pending.push((left_value, right_value));
                pending.push((left_key, right_key));
            }
            (Ty::Struct(left, left_args), Ty::Struct(right, right_args)) if left == right => {
                pending.extend(left_args.iter().zip(right_args).rev())
            }
            (Ty::Enum(left, left_args), Ty::Enum(right, right_args)) if left == right => {
                pending.extend(left_args.iter().zip(right_args).rev())
            }
            _ => {}
        }
    }
}
