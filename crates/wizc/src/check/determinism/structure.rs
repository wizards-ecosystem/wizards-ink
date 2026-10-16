use super::*;

#[derive(Clone, Copy)]
struct PatternStep {
    pat: PatId,
    value: ValueId,
}

#[derive(Clone, Copy)]
pub(super) enum BoundType<'a> {
    Missing,
    Exact(&'a Ty),
    Conflict,
}

impl<'a> Checker<'a, '_> {
    pub(super) fn assignment_place(
        &mut self,
        module: ModuleId,
        mut expr: ExprId,
        value: &mut ValueId,
    ) -> Result<Option<(EnvPlace, PathId)>, CompilerError> {
        let mut path = None;
        loop {
            self.budget.work(1)?;
            match self.ast(module).expr(expr).kind {
                ExprKind::Name(_) => {
                    self.budget.lookup(4)?;
                    let root = match self.tables(module).name_res.get(&expr) {
                        Some(NameRes::Local(slot)) => EnvPlace::Local(*slot),
                        Some(NameRes::Capture(index)) => EnvPlace::Capture(*index),
                        _ => return Ok(None),
                    };
                    self.budget.poll()?;
                    return Ok(Some((root, path)));
                }
                ExprKind::Field {
                    base,
                    optional: false,
                    ..
                } => {
                    self.budget.lookup(4)?;
                    let Some(field) = self.tables(module).field_res.get(&expr).copied() else {
                        return Ok(None);
                    };
                    path =
                        self.workspace
                            .path_prepend(self.budget, Projection::Field(field), path)?;
                    expr = base;
                }
                ExprKind::Index { base, index } => {
                    self.budget.lookup(4)?;
                    match self.tables(module).index_kind.get(&expr) {
                        Some(IndexKind::ListIndex | IndexKind::MapKey) => {
                            let key = self.index_key(module, index);
                            path = self.workspace.path_prepend(
                                self.budget,
                                Projection::Element(key),
                                path,
                            )?;
                        }
                        Some(IndexKind::ListSlice) => {
                            match self.workspace.path_first(path) {
                                Some(Projection::Element(_)) => {
                                    path = self.workspace.path_tail(path);
                                }
                                None => {
                                    *value = self.workspace.value_projected(
                                        self.budget,
                                        *value,
                                        Projection::Element(IndexKey::Any),
                                    )?;
                                }
                                _ => return Ok(None),
                            }
                            path = self.workspace.path_prepend(
                                self.budget,
                                Projection::Element(IndexKey::Any),
                                path,
                            )?;
                        }
                        None => return Ok(None),
                    }
                    expr = base;
                }
                _ => return Ok(None),
            }
        }
    }

    pub(super) fn bind_pattern(
        &mut self,
        module: ModuleId,
        pat: PatId,
        value: ValueId,
        env: EnvId,
        tick: u64,
    ) -> Result<EnvId, CompilerError> {
        let mut pending = Stack::new(self.budget)?;
        if let Err(error) = pending.push(self.budget, PatternStep { pat, value }) {
            return pending.finish(self.budget, Err(error));
        }
        let mut updates = match LocalUpdates::new(self.budget) {
            Ok(updates) => updates,
            Err(error) => return pending.finish(self.budget, Err(error)),
        };
        let result = (|| {
            while let Some(PatternStep { pat, value }) = pending.pop(self.budget)? {
                self.budget.work(1)?;
                self.budget.lookup(4)?;
                if let Some(PatRes::Binding(slot)) = self.tables(module).pat_res.get(&pat) {
                    updates.push(self.budget, *slot, value, tick)?;
                    continue;
                }
                match &self.ast(module).pat(pat).kind {
                    ast::PatKind::Tuple(parts) => {
                        for (index, part) in parts.iter().enumerate().rev() {
                            self.budget.work(1)?;
                            let field =
                                u32::try_from(index).map_err(|_| self.budget.overflow_error())?;
                            let value = self.workspace.value_projected(
                                self.budget,
                                value,
                                Projection::Field(field),
                            )?;
                            pending.push(self.budget, PatternStep { pat: *part, value })?;
                        }
                    }
                    ast::PatKind::Or(parts) => {
                        for part in parts.iter().rev() {
                            self.budget.work(1)?;
                            pending.push(self.budget, PatternStep { pat: *part, value })?;
                        }
                    }
                    ast::PatKind::Wildcard(parts) => {
                        for part in parts.iter().rev() {
                            self.budget.work(1)?;
                            let value = self.workspace.value_unknown(self.budget)?;
                            pending.push(self.budget, PatternStep { pat: *part, value })?;
                        }
                    }
                    ast::PatKind::Path {
                        args: Some(args), ..
                    } => {
                        self.budget.lookup(4)?;
                        match self.tables(module).pat_res.get(&pat) {
                            Some(PatRes::Struct { fields, .. }) => {
                                for (field, part) in fields.iter().rev() {
                                    self.budget.work(1)?;
                                    let projected = self.workspace.value_projected(
                                        self.budget,
                                        value,
                                        Projection::Field(*field),
                                    )?;
                                    pending.push(
                                        self.budget,
                                        PatternStep {
                                            pat: *part,
                                            value: projected,
                                        },
                                    )?;
                                }
                            }
                            Some(PatRes::Variant { variant, .. }) => {
                                let variant = self.workspace.value_projected(
                                    self.budget,
                                    value,
                                    Projection::Variant(*variant),
                                )?;
                                for (index, arg) in args.args.iter().enumerate().rev() {
                                    self.budget.work(1)?;
                                    let field = u32::try_from(index)
                                        .map_err(|_| self.budget.overflow_error())?;
                                    let projected = self.workspace.value_projected(
                                        self.budget,
                                        variant,
                                        Projection::Field(field),
                                    )?;
                                    pending.push(
                                        self.budget,
                                        PatternStep {
                                            pat: arg.pat,
                                            value: projected,
                                        },
                                    )?;
                                }
                            }
                            _ => {
                                for arg in args.args.iter().rev() {
                                    self.budget.work(1)?;
                                    let value = self.workspace.value_unknown(self.budget)?;
                                    pending.push(
                                        self.budget,
                                        PatternStep {
                                            pat: arg.pat,
                                            value,
                                        },
                                    )?;
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            self.budget.poll()?;
            Ok(())
        })();
        let result = pending.finish(self.budget, result);
        match result {
            Ok(()) => self
                .workspace
                .env_bind_local_updates(self.budget, env, updates),
            Err(error) => updates.finish(self.budget, Err(error)),
        }
    }
}

pub(super) fn ty_mentions_any_param(
    budget: &dyn Budget,
    ty: &Ty,
    params: &[u32],
) -> Result<bool, CompilerError> {
    let mut pending = Stack::new(budget)?;
    if let Err(error) = pending.push(budget, ty) {
        return pending.finish(budget, Err(error));
    }
    let result = (|| {
        while let Some(ty) = pending.pop(budget)? {
            budget.work(1)?;
            match ty {
                Ty::Param(index) => {
                    for param in params {
                        budget.work(1)?;
                        if param == index {
                            return Ok(true);
                        }
                    }
                }
                Ty::Tuple(parts) | Ty::Struct(_, parts) | Ty::Enum(_, parts) => {
                    for part in parts.iter().rev() {
                        budget.work(1)?;
                        pending.push(budget, part)?;
                    }
                }
                Ty::List(inner)
                | Ty::Set(inner)
                | Ty::Deque(inner)
                | Ty::Heap(inner)
                | Ty::Task(inner)
                | Ty::Chan(inner) => pending.push(budget, inner)?,
                Ty::Map(key, value) => {
                    pending.push(budget, value)?;
                    pending.push(budget, key)?;
                }
                Ty::Fn(arguments, result, _) => {
                    pending.push(budget, result)?;
                    for argument in arguments.iter().rev() {
                        budget.work(1)?;
                        pending.push(budget, argument)?;
                    }
                }
                _ => {}
            }
        }
        Ok(false)
    })();
    pending.finish(budget, result)
}

pub(super) fn bind_type_arg<'a>(
    budget: &dyn Budget,
    template: &'a Ty,
    actual: &'a Ty,
    parameter: u32,
) -> Result<BoundType<'a>, CompilerError> {
    let mut pending = Stack::new(budget)?;
    if let Err(error) = pending.push(budget, (template, actual)) {
        return pending.finish(budget, Err(error));
    }
    let mut found = None;
    let result = (|| {
        while let Some((template, actual)) = pending.pop(budget)? {
            budget.work(1)?;
            match (template, actual) {
                (Ty::Param(index), actual) if *index == parameter => match found {
                    None => found = Some(actual),
                    Some(previous) if !ty_equal(budget, previous, actual)? => {
                        return Ok(BoundType::Conflict);
                    }
                    Some(_) => {}
                },
                (Ty::Tuple(left), Ty::Tuple(right)) => {
                    for pair in left.iter().zip(right).rev() {
                        budget.work(1)?;
                        pending.push(budget, pair)?;
                    }
                }
                (Ty::Fn(left, left_result, _), Ty::Fn(right, right_result, _)) => {
                    pending.push(budget, (left_result, right_result))?;
                    for pair in left.iter().zip(right).rev() {
                        budget.work(1)?;
                        pending.push(budget, pair)?;
                    }
                }
                (Ty::List(left), Ty::List(right))
                | (Ty::Set(left), Ty::Set(right))
                | (Ty::Deque(left), Ty::Deque(right))
                | (Ty::Heap(left), Ty::Heap(right))
                | (Ty::Task(left), Ty::Task(right))
                | (Ty::Chan(left), Ty::Chan(right)) => {
                    pending.push(budget, (left, right))?;
                }
                (Ty::Map(left_key, left_value), Ty::Map(right_key, right_value)) => {
                    pending.push(budget, (left_value, right_value))?;
                    pending.push(budget, (left_key, right_key))?;
                }
                (Ty::Struct(left, left_args), Ty::Struct(right, right_args)) if left == right => {
                    for pair in left_args.iter().zip(right_args).rev() {
                        budget.work(1)?;
                        pending.push(budget, pair)?;
                    }
                }
                (Ty::Enum(left, left_args), Ty::Enum(right, right_args)) if left == right => {
                    for pair in left_args.iter().zip(right_args).rev() {
                        budget.work(1)?;
                        pending.push(budget, pair)?;
                    }
                }
                _ => {}
            }
        }
        Ok(found.map_or(BoundType::Missing, BoundType::Exact))
    })();
    pending.finish(budget, result)
}

fn ty_equal(budget: &dyn Budget, left: &Ty, right: &Ty) -> Result<bool, CompilerError> {
    let mut pending = Stack::new(budget)?;
    if let Err(error) = pending.push(budget, (left, right)) {
        return pending.finish(budget, Err(error));
    }
    let result = (|| {
        while let Some((left, right)) = pending.pop(budget)? {
            budget.work(1)?;
            match (left, right) {
                (Ty::Fixed(left), Ty::Fixed(right)) if left == right => {}
                (Ty::Raw(left), Ty::Raw(right)) if left == right => {}
                (Ty::Int, Ty::Int)
                | (Ty::Float, Ty::Float)
                | (Ty::Bool, Ty::Bool)
                | (Ty::Str, Ty::Str)
                | (Ty::Never, Ty::Never)
                | (Ty::Error, Ty::Error) => {}
                (Ty::Param(left), Ty::Param(right)) | (Ty::Var(left), Ty::Var(right))
                    if left == right => {}
                (Ty::Tuple(left), Ty::Tuple(right)) if left.len() == right.len() => {
                    for pair in left.iter().zip(right).rev() {
                        budget.work(1)?;
                        pending.push(budget, pair)?;
                    }
                }
                (Ty::Fn(left, left_result, _), Ty::Fn(right, right_result, _))
                    if left.len() == right.len() =>
                {
                    pending.push(budget, (left_result, right_result))?;
                    for pair in left.iter().zip(right).rev() {
                        budget.work(1)?;
                        pending.push(budget, pair)?;
                    }
                }
                (Ty::List(left), Ty::List(right))
                | (Ty::Set(left), Ty::Set(right))
                | (Ty::Deque(left), Ty::Deque(right))
                | (Ty::Heap(left), Ty::Heap(right))
                | (Ty::Task(left), Ty::Task(right))
                | (Ty::Chan(left), Ty::Chan(right)) => pending.push(budget, (left, right))?,
                (Ty::Map(left_key, left_value), Ty::Map(right_key, right_value)) => {
                    pending.push(budget, (left_value, right_value))?;
                    pending.push(budget, (left_key, right_key))?;
                }
                (Ty::Struct(left, left_args), Ty::Struct(right, right_args))
                    if left == right && left_args.len() == right_args.len() =>
                {
                    for pair in left_args.iter().zip(right_args).rev() {
                        budget.work(1)?;
                        pending.push(budget, pair)?;
                    }
                }
                (Ty::Enum(left, left_args), Ty::Enum(right, right_args))
                    if left == right && left_args.len() == right_args.len() =>
                {
                    for pair in left_args.iter().zip(right_args).rev() {
                        budget.work(1)?;
                        pending.push(budget, pair)?;
                    }
                }
                _ => return Ok(false),
            }
        }
        Ok(true)
    })();
    pending.finish(budget, result)
}
