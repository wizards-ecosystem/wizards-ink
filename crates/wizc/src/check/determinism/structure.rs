use crate::ast::{self, ExprId, ExprKind, PatId};
use crate::check::types::{ModuleId, Ty};
use crate::check::{IndexKind, NameRes, PatRes};
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;

use super::driver::Traversal;
use super::storage::{EnvId, LocalUpdates, PathId, Projection, Stack, ValueId};
use super::{Checker, EnvPlace};

#[derive(Clone, Copy)]
struct PatternStep {
    pat: PatId,
    value: ValueId,
}

#[derive(Clone, Copy)]
pub(super) enum BoundType<'ty> {
    Missing,
    Exact(&'ty Ty),
    Conflict,
}

impl Checker<'_, '_> {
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
                    let root = match self.tables(module).name_resolutions.get(&expr) {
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
                    let Some(field) = self.tables(module).field_resolutions.get(&expr).copied()
                    else {
                        return Ok(None);
                    };
                    path =
                        self.workspace
                            .path_prepend(self.budget, Projection::Field(field), path)?;
                    expr = base;
                }
                ExprKind::Index { base, index } => {
                    let Some(indexed) =
                        self.indexed_place_path(module, expr, index, path, value)?
                    else {
                        return Ok(None);
                    };
                    path = indexed;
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
        born: u64,
    ) -> Result<EnvId, CompilerError> {
        Ok(self.bind_pattern_slots(module, pat, value, env, born)?.0)
    }

    /// The binding of a pattern in the frame being walked, for the loops that frame is running.
    pub(super) fn bind_frame_pattern(
        &mut self,
        pat: PatId,
        value: ValueId,
        work: &mut Traversal<'_>,
    ) -> Result<(), CompilerError> {
        let (env, first) =
            self.bind_pattern_slots(work.module, pat, value, work.env, work.state.suspensions)?;
        work.env = env;
        if let Some(first) = first {
            self.workspace.loops_note_bound(
                self.budget,
                work.state.loops,
                work.state.call_context,
                work.owner,
                first,
            )?;
        }
        Ok(())
    }

    fn indexed_place_path(
        &mut self,
        module: ModuleId,
        expr: ExprId,
        index: ExprId,
        path: PathId,
        value: &mut ValueId,
    ) -> Result<Option<PathId>, CompilerError> {
        self.budget.lookup(4)?;
        match self.tables(module).index_kind.get(&expr) {
            Some(IndexKind::ListIndex | IndexKind::MapKey) => {
                let key = self.index_key(module, index);
                self.workspace
                    .path_prepend(self.budget, Projection::Element(key), path)
                    .map(Some)
            }
            Some(IndexKind::ListSlice) => self.sliced_place_path(path, value),
            None => Ok(None),
        }
    }

    fn bind_pattern_slots(
        &mut self,
        module: ModuleId,
        pat: PatId,
        value: ValueId,
        env: EnvId,
        born: u64,
    ) -> Result<(EnvId, Option<u32>), CompilerError> {
        let mut first = None;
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
                if let Some(PatRes::Binding(slot)) =
                    self.tables(module).pattern_resolutions.get(&pat)
                {
                    updates.push_update(self.budget, *slot, value, born)?;
                    first = Some(first.map_or(*slot, |held: u32| held.min(*slot)));
                    continue;
                }
                self.push_pattern_parts(module, pat, value, &mut pending)?;
            }
            self.budget.poll()?;
            Ok(())
        })();
        let result = pending.finish(self.budget, result);
        match result {
            Ok(()) => self
                .workspace
                .env_bind_local_updates(self.budget, env, updates)
                .map(|env| (env, first)),
            Err(error) => updates.finish(self.budget, Err(error)),
        }
    }

    fn sliced_place_path(
        &mut self,
        mut path: PathId,
        value: &mut ValueId,
    ) -> Result<Option<PathId>, CompilerError> {
        match self.workspace.path_first(path) {
            Some(Projection::Element(_)) => path = self.workspace.path_tail(path),
            None => {
                *value =
                    self.workspace
                        .value_projected(self.budget, *value, Projection::ANY_ELEMENT)?;
            }
            _ => return Ok(None),
        }
        self.workspace
            .path_prepend(self.budget, Projection::ANY_ELEMENT, path)
            .map(Some)
    }

    fn push_pattern_parts(
        &mut self,
        module: ModuleId,
        pat: PatId,
        value: ValueId,
        pending: &mut Stack<PatternStep>,
    ) -> Result<(), CompilerError> {
        match &self.ast(module).pat(pat).kind {
            ast::PatKind::Tuple(parts) => {
                for (index, part) in parts.iter().enumerate().rev() {
                    self.budget.work(1)?;
                    let field = u32::try_from(index).map_err(|_| self.budget.overflow_error())?;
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
            } => self.push_path_pattern_parts(module, pat, args, value, pending)?,
            _ => {}
        }
        Ok(())
    }

    fn push_path_pattern_parts(
        &mut self,
        module: ModuleId,
        pat: PatId,
        args: &ast::PatArgs,
        value: ValueId,
        pending: &mut Stack<PatternStep>,
    ) -> Result<(), CompilerError> {
        self.budget.lookup(4)?;
        match self.tables(module).pattern_resolutions.get(&pat) {
            Some(PatRes::Struct { fields, .. }) => self.push_field_parts(fields, value, pending),
            Some(PatRes::Variant {
                variant, fields, ..
            }) => {
                let variant = self.workspace.value_projected(
                    self.budget,
                    value,
                    Projection::Variant(*variant),
                )?;
                self.push_field_parts(fields, variant, pending)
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
                Ok(())
            }
        }
    }

    fn push_field_parts(
        &mut self,
        fields: &[(u32, PatId)],
        value: ValueId,
        pending: &mut Stack<PatternStep>,
    ) -> Result<(), CompilerError> {
        for (field, part) in fields.iter().rev() {
            self.budget.work(1)?;
            let projected =
                self.workspace
                    .value_projected(self.budget, value, Projection::Field(*field))?;
            pending.push(
                self.budget,
                PatternStep {
                    pat: *part,
                    value: projected,
                },
            )?;
        }
        Ok(())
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
                    if param_listed(budget, params, *index)? {
                        return Ok(true);
                    }
                }
                Ty::Tuple(parts) | Ty::Struct(_, parts) | Ty::Enum(_, parts) => {
                    push_types_reversed(budget, &mut pending, parts)?;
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
                    push_types_reversed(budget, &mut pending, arguments)?;
                }
                _ => {}
            }
        }
        Ok(false)
    })();
    pending.finish(budget, result)
}

pub(super) fn bind_type_arg<'template>(
    budget: &dyn Budget,
    template: &'template Ty,
    actual: &'template Ty,
    parameter: u32,
) -> Result<BoundType<'template>, CompilerError> {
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
                    push_type_pairs(budget, &mut pending, left, right)?;
                }
                (Ty::Fn(left, left_result, _), Ty::Fn(right, right_result, _)) => {
                    pending.push(budget, (left_result, right_result))?;
                    push_type_pairs(budget, &mut pending, left, right)?;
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
                    push_type_pairs(budget, &mut pending, left_args, right_args)?;
                }
                (Ty::Enum(left, left_args), Ty::Enum(right, right_args)) if left == right => {
                    push_type_pairs(budget, &mut pending, left_args, right_args)?;
                }
                _ => {}
            }
        }
        Ok(found.map_or(BoundType::Missing, BoundType::Exact))
    })();
    pending.finish(budget, result)
}

pub(super) fn ty_equal(budget: &dyn Budget, left: &Ty, right: &Ty) -> Result<bool, CompilerError> {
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
                | (Ty::Bytes, Ty::Bytes)
                | (Ty::Never, Ty::Never)
                | (Ty::Error, Ty::Error) => {}
                (Ty::Param(left), Ty::Param(right)) | (Ty::Var(left), Ty::Var(right))
                    if left == right => {}
                (Ty::Tuple(left), Ty::Tuple(right)) if left.len() == right.len() => {
                    push_type_pairs(budget, &mut pending, left, right)?;
                }
                (Ty::Fn(left, left_result, _), Ty::Fn(right, right_result, _))
                    if left.len() == right.len() =>
                {
                    pending.push(budget, (left_result, right_result))?;
                    push_type_pairs(budget, &mut pending, left, right)?;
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
                    push_type_pairs(budget, &mut pending, left_args, right_args)?;
                }
                (Ty::Enum(left, left_args), Ty::Enum(right, right_args))
                    if left == right && left_args.len() == right_args.len() =>
                {
                    push_type_pairs(budget, &mut pending, left_args, right_args)?;
                }
                _ => return Ok(false),
            }
        }
        Ok(true)
    })();
    pending.finish(budget, result)
}

fn param_listed(budget: &dyn Budget, params: &[u32], index: u32) -> Result<bool, CompilerError> {
    for param in params {
        budget.work(1)?;
        if *param == index {
            return Ok(true);
        }
    }
    Ok(false)
}

fn push_types_reversed<'ty>(
    budget: &dyn Budget,
    pending: &mut Stack<&'ty Ty>,
    types: &'ty [Ty],
) -> Result<(), CompilerError> {
    for ty in types.iter().rev() {
        budget.work(1)?;
        pending.push(budget, ty)?;
    }
    Ok(())
}

fn push_type_pairs<'ty>(
    budget: &dyn Budget,
    pending: &mut Stack<(&'ty Ty, &'ty Ty)>,
    left: &'ty [Ty],
    right: &'ty [Ty],
) -> Result<(), CompilerError> {
    for pair in left.iter().zip(right).rev() {
        budget.work(1)?;
        pending.push(budget, pair)?;
    }
    Ok(())
}
