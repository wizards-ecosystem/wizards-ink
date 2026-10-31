mod solver;

use crate::check::types::{EnumId, StructId};

use super::*;

pub(super) struct ChannelShapes;

impl ChannelShapes {
    pub(super) fn solve(
        budget: &dyn Budget,
        world: &World,
        workspace: &mut Workspace<'_>,
        pass: Option<&mut crate::check::definitions::globals::ReachPass<'_>>,
    ) -> Result<(), CompilerError> {
        solver::solve(budget, world, workspace, pass)
    }

    pub(super) fn may_hold(
        budget: &dyn Budget,
        workspace: &Workspace<'_>,
        ty: &Ty,
    ) -> Result<bool, CompilerError> {
        formula_for(budget, workspace, std::iter::once(ty))?
            .use_with(budget, |always, params| Ok(always || !params.is_empty()))
    }
}

#[must_use]
struct FormulaScratch {
    always: bool,
    params: retire::Transferred<Vec<u32>>,
}

impl FormulaScratch {
    fn use_with<R: Copy>(
        self,
        budget: &dyn Budget,
        use_formula: impl FnOnce(bool, &[u32]) -> Result<R, CompilerError>,
    ) -> Result<R, CompilerError> {
        let result = use_formula(self.always, self.params.as_ref());
        self.params.finish_in(budget, result)
    }
}

#[derive(Clone, Copy)]
enum Shape {
    Struct(usize),
    Enum(usize),
}

#[derive(Clone, Copy)]
enum Purpose {
    External(Site),
    Cleanup,
}

#[derive(Clone, Copy)]
struct ProjectStep<'ty> {
    ty: TypeRef<'ty>,
    reverse_path: PathId,
    active: NominalStackId,
    reverse_moved: PathId,
    moved_depth: Option<usize>,
}

struct ProjectedChild<'ty, 'path> {
    ty: TypeRef<'ty>,
    projections: &'path [Projection<'ty>],
    moved_field: Option<u32>,
}

#[derive(Clone, Copy)]
enum TypeKind {
    Channel,
    Unknown,
    Elements,
    Map,
    Tuple(usize),
    Task,
    Struct(StructId),
    Enum(EnumId),
    Other,
}

#[derive(Clone, Copy)]
enum Child {
    Inner,
    MapKey,
    MapValue,
    Part(usize),
}

impl<'budget> Checker<'budget, '_> {
    pub(super) fn cleanup_leaves(
        &mut self,
        ty: Ty,
        moved: &[Vec<u32>],
    ) -> Result<Segment, CompilerError> {
        let ty = self.workspace.push_type(self.budget, ty)?;
        let (_, leaves) =
            self.project_type(TypeRef::Stored(ty), moved, Purpose::Cleanup, Some(0))?;
        Ok(leaves)
    }

    pub(super) fn external_value(
        &mut self,
        ty: &'budget Ty,
        site: Site,
    ) -> Result<ValueId, CompilerError> {
        if !ChannelShapes::may_hold(self.budget, self.workspace, ty)? {
            self.budget.poll()?;
            return Ok(None);
        }
        let (value, _) =
            self.project_type(TypeRef::Borrowed(ty), &[], Purpose::External(site), Some(0))?;
        Ok(value)
    }

    fn project_type(
        &mut self,
        ty: TypeRef<'budget>,
        moved: &[Vec<u32>],
        purpose: Purpose,
        moved_depth: Option<usize>,
    ) -> Result<(ValueId, Segment), CompilerError> {
        let cleanup_start = self.workspace.cleanup_start();
        let mut pending = Stack::new(self.budget)?;
        let root = ProjectStep {
            ty,
            reverse_path: None,
            active: None,
            reverse_moved: None,
            moved_depth,
        };
        if let Err(error) = pending.push(self.budget, root) {
            return pending.finish(self.budget, Err(error));
        }
        let mut value = self.workspace.begin_value();
        let result = (|| {
            while let Some(step) = pending.pop(self.budget)? {
                self.budget.work(1)?;
                if moved_exact(self.budget, self.workspace, moved, step)? {
                    continue;
                }
                match type_kind(self.workspace, step.ty) {
                    TypeKind::Channel => {
                        if let Purpose::External(site) = purpose {
                            let path =
                                forward_path(self.budget, self.workspace, step.reverse_path)?;
                            self.workspace.value_push_external(
                                self.budget,
                                &mut value,
                                site,
                                path,
                            )?;
                        }
                    }
                    TypeKind::Unknown => {
                        if matches!(purpose, Purpose::External(_)) {
                            let path =
                                forward_path(self.budget, self.workspace, step.reverse_path)?;
                            self.workspace.value_push_unknown_path(
                                self.budget,
                                &mut value,
                                path,
                            )?;
                        }
                    }
                    TypeKind::Elements => {
                        let ty = child_type(self.budget, self.workspace, step.ty, Child::Inner)?;
                        push_projected(
                            self.budget,
                            self.workspace,
                            &mut pending,
                            step,
                            ProjectedChild {
                                ty,
                                projections: &[Projection::Element(IndexKey::Any)],
                                moved_field: None,
                            },
                        )?;
                    }
                    TypeKind::Map => {
                        let key_ty =
                            child_type(self.budget, self.workspace, step.ty, Child::MapKey)?;
                        push_projected(
                            self.budget,
                            self.workspace,
                            &mut pending,
                            step,
                            ProjectedChild {
                                ty: key_ty,
                                projections: &[Projection::MapKey(IndexKey::Any)],
                                moved_field: None,
                            },
                        )?;
                        let value_ty =
                            child_type(self.budget, self.workspace, step.ty, Child::MapValue)?;
                        push_projected(
                            self.budget,
                            self.workspace,
                            &mut pending,
                            step,
                            ProjectedChild {
                                ty: value_ty,
                                projections: &[Projection::Element(IndexKey::Any)],
                                moved_field: None,
                            },
                        )?;
                    }
                    TypeKind::Tuple(count) => {
                        for index in (0..count).rev() {
                            self.budget.work(1)?;
                            let field =
                                u32::try_from(index).map_err(|_| self.budget.overflow_error())?;
                            let ty = child_type(
                                self.budget,
                                self.workspace,
                                step.ty,
                                Child::Part(index),
                            )?;
                            push_projected(
                                self.budget,
                                self.workspace,
                                &mut pending,
                                step,
                                ProjectedChild {
                                    ty,
                                    projections: &[Projection::Field(field)],
                                    moved_field: Some(field),
                                },
                            )?;
                        }
                    }
                    TypeKind::Task => {
                        if matches!(purpose, Purpose::External(_) | Purpose::Cleanup) {
                            let ty =
                                child_type(self.budget, self.workspace, step.ty, Child::Inner)?;
                            push_projected(
                                self.budget,
                                self.workspace,
                                &mut pending,
                                step,
                                ProjectedChild {
                                    ty,
                                    projections: &[Projection::TaskResult],
                                    moved_field: None,
                                },
                            )?;
                        }
                    }
                    TypeKind::Struct(id) => {
                        let info = self.world.struct_info(id);
                        if matches!(purpose, Purpose::Cleanup) && info.is_resource {
                            if let Some(close) = info.close {
                                let path =
                                    forward_path(self.budget, self.workspace, step.reverse_path)?;
                                self.workspace.push_cleanup_leaf(
                                    self.budget,
                                    CleanupLeaf {
                                        close,
                                        path,
                                        ty: step.ty,
                                        imprecise: false,
                                    },
                                )?;
                            }
                            continue;
                        }
                        let nominal = CleanupNominal::Struct(id.0);
                        if self
                            .workspace
                            .nominal_contains(self.budget, step.active, nominal)?
                        {
                            self.project_recursive(step, purpose, &mut value)?;
                            continue;
                        }
                        let active =
                            self.workspace
                                .nominal_push(self.budget, step.active, nominal)?;
                        for (index, (_, field)) in info.fields.iter().enumerate().rev() {
                            self.budget.work(1)?;
                            let index =
                                u32::try_from(index).map_err(|_| self.budget.overflow_error())?;
                            let ty =
                                instantiate_field(self.budget, self.workspace, step.ty, field)?;
                            push_projected(
                                self.budget,
                                self.workspace,
                                &mut pending,
                                ProjectStep { active, ..step },
                                ProjectedChild {
                                    ty,
                                    projections: &[Projection::Field(index)],
                                    moved_field: Some(index),
                                },
                            )?;
                        }
                    }
                    TypeKind::Enum(id) => {
                        let nominal = CleanupNominal::Enum(id.0);
                        if self
                            .workspace
                            .nominal_contains(self.budget, step.active, nominal)?
                        {
                            self.project_recursive(step, purpose, &mut value)?;
                            continue;
                        }
                        let active =
                            self.workspace
                                .nominal_push(self.budget, step.active, nominal)?;
                        for (variant, (_, fields)) in
                            self.world.enum_info(id).variants.iter().enumerate().rev()
                        {
                            self.budget.work(1)?;
                            let variant =
                                u32::try_from(variant).map_err(|_| self.budget.overflow_error())?;
                            for (index, field) in fields.iter().enumerate().rev() {
                                self.budget.work(1)?;
                                let index = u32::try_from(index)
                                    .map_err(|_| self.budget.overflow_error())?;
                                let ty =
                                    instantiate_field(self.budget, self.workspace, step.ty, field)?;
                                push_projected(
                                    self.budget,
                                    self.workspace,
                                    &mut pending,
                                    ProjectStep { active, ..step },
                                    ProjectedChild {
                                        ty,
                                        projections: &[
                                            Projection::Variant(variant),
                                            Projection::Field(index),
                                        ],
                                        moved_field: Some(index),
                                    },
                                )?;
                            }
                        }
                    }
                    TypeKind::Other => {}
                }
            }
            let value = self.workspace.finish_value_build(self.budget, value)?;
            let leaves = self.workspace.cleanup_segment(self.budget, cleanup_start)?;
            self.budget.poll()?;
            Ok((value, leaves))
        })();
        pending.finish(self.budget, result)
    }

    fn project_recursive(
        &mut self,
        step: ProjectStep<'budget>,
        purpose: Purpose,
        value: &mut ValueBuild,
    ) -> Result<(), CompilerError> {
        let path = forward_path(self.budget, self.workspace, step.reverse_path)?;
        match purpose {
            Purpose::External(_) => {
                let may_hold = {
                    let ty = self.workspace.type_ref(step.ty);
                    ChannelShapes::may_hold(self.budget, self.workspace, ty)?
                };
                if may_hold {
                    self.workspace
                        .value_push_unknown_path(self.budget, value, path)?;
                }
                Ok(())
            }
            Purpose::Cleanup => {
                let closes = {
                    let ty = self.workspace.type_ref(step.ty);
                    self.world.cleanup_fns_in(self.budget, ty)?
                };
                let result = (|| {
                    let error_ty = if closes.is_empty() {
                        None
                    } else {
                        let ty = RetirementPermit::new(self.budget, 1)?
                            .create(|| Ty::Error)
                            .into_inner();
                        Some(self.workspace.push_type(self.budget, ty)?)
                    };
                    for close in &closes {
                        self.budget.work(1)?;
                        self.workspace.push_cleanup_leaf(
                            self.budget,
                            CleanupLeaf {
                                close: *close,
                                path,
                                ty: TypeRef::Stored(
                                    error_ty.expect("an imprecise cleanup has an error type"),
                                ),
                                imprecise: true,
                            },
                        )?;
                    }
                    self.budget.poll()
                })();
                retire::finish(self.budget, closes, result)
            }
        }
    }
}

fn formula_for<'roots>(
    budget: &dyn Budget,
    workspace: &Workspace<'_>,
    roots: impl IntoIterator<Item = &'roots Ty>,
) -> Result<FormulaScratch, CompilerError> {
    let mut pending = Stack::new(budget)?;
    let mut params = match TransferredVec::new(budget) {
        Ok(params) => params,
        Err(error) => {
            return Err(retire::reject_owner(budget, pending, error));
        }
    };
    let result = (|| {
        for ty in roots {
            budget.work(1)?;
            pending.push(budget, ty)?;
        }
        let mut always = false;
        while let Some(ty) = pending.pop(budget)? {
            budget.work(1)?;
            match ty {
                Ty::Chan(_) | Ty::Var(_) | Ty::Error => always = true,
                Ty::Param(index) => push_param(budget, &mut params, *index)?,
                Ty::List(inner)
                | Ty::Set(inner)
                | Ty::Deque(inner)
                | Ty::Heap(inner)
                | Ty::Task(inner) => pending.push(budget, inner)?,
                Ty::Map(key, value) => {
                    pending.push(budget, value)?;
                    pending.push(budget, key)?;
                }
                Ty::Tuple(parts) => {
                    for part in parts.iter().rev() {
                        budget.work(1)?;
                        pending.push(budget, part)?;
                    }
                }
                Ty::Struct(_, args) | Ty::Enum(_, args) => {
                    let shape = match ty {
                        Ty::Struct(id, _) => Shape::Struct(id.0 as usize),
                        Ty::Enum(id, _) => Shape::Enum(id.0 as usize),
                        _ => unreachable!("a nominal type has a nominal shape"),
                    };
                    let formula = workspace.formula(shape_id(budget, workspace, shape)?);
                    always |= formula.always;
                    for index in workspace.formula_params(formula).iter().rev() {
                        budget.work(1)?;
                        match args.get(*index as usize) {
                            Some(arg) => pending.push(budget, arg)?,
                            None => always = true,
                        }
                    }
                }
                Ty::Fn(..)
                | Ty::Never
                | Ty::Int
                | Ty::Float
                | Ty::Fixed(_)
                | Ty::Raw(_)
                | Ty::Bool
                | Ty::Str
                | Ty::Bytes => {}
            }
        }
        budget.poll()?;
        Ok(always)
    })();
    let result = pending.finish(budget, result);
    let mut params = params.finish();
    let result = match result {
        Ok(always) => canonicalize_params(budget, params.as_mut()).map(|()| always),
        Err(error) => Err(error),
    };
    match result {
        Ok(always) => Ok(FormulaScratch { always, params }),
        Err(error) => Err(params.reject_in(budget, error)),
    }
}

fn moved_exact(
    budget: &dyn Budget,
    workspace: &Workspace<'_>,
    moved: &[Vec<u32>],
    step: ProjectStep<'_>,
) -> Result<bool, CompilerError> {
    let Some(depth) = step.moved_depth else {
        return Ok(false);
    };
    for candidate in moved {
        budget.work(1)?;
        if candidate.len() != depth {
            continue;
        }
        let mut path = step.reverse_moved;
        let mut matches = true;
        for expected in candidate.iter().rev() {
            budget.work(1)?;
            match workspace.path_first(path) {
                Some(Projection::Field(actual)) if actual == *expected => {
                    path = workspace.path_tail(path);
                }
                _ => {
                    matches = false;
                    break;
                }
            }
        }
        if matches && path.is_none() {
            budget.poll()?;
            return Ok(true);
        }
    }
    Ok(false)
}

fn type_kind(workspace: &Workspace<'_>, ty: TypeRef<'_>) -> TypeKind {
    match workspace.type_ref(ty) {
        Ty::Chan(_) => TypeKind::Channel,
        Ty::Param(_) | Ty::Var(_) | Ty::Error => TypeKind::Unknown,
        Ty::List(_) | Ty::Set(_) | Ty::Deque(_) | Ty::Heap(_) => TypeKind::Elements,
        Ty::Map(..) => TypeKind::Map,
        Ty::Tuple(parts) => TypeKind::Tuple(parts.len()),
        Ty::Task(_) => TypeKind::Task,
        Ty::Struct(id, _) => TypeKind::Struct(*id),
        Ty::Enum(id, _) => TypeKind::Enum(*id),
        Ty::Fn(..)
        | Ty::Never
        | Ty::Int
        | Ty::Float
        | Ty::Fixed(_)
        | Ty::Raw(_)
        | Ty::Bool
        | Ty::Str
        | Ty::Bytes => TypeKind::Other,
    }
}

fn forward_path(
    budget: &dyn Budget,
    workspace: &mut Workspace<'_>,
    mut reverse: PathId,
) -> Result<PathId, CompilerError> {
    let mut path = None;
    while let Some(projection) = workspace.path_first(reverse) {
        budget.work(1)?;
        path = workspace.path_prepend(budget, projection, path)?;
        reverse = workspace.path_tail(reverse);
    }
    budget.poll()?;
    Ok(path)
}

fn child_type<'workspace>(
    budget: &dyn Budget,
    workspace: &mut Workspace<'workspace>,
    parent: TypeRef<'workspace>,
    child: Child,
) -> Result<TypeRef<'workspace>, CompilerError> {
    match parent {
        TypeRef::Borrowed(ty) => select_child(ty, child)
            .map(TypeRef::Borrowed)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated)),
        TypeRef::Stored(id) => {
            let child = {
                let ty = workspace
                    .types
                    .values
                    .get(id)
                    .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
                select_child(ty, child)
                    .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?
                    .copy_prepaid_in(budget)?
            };
            workspace
                .push_type_prepaid(budget, child)
                .map(TypeRef::Stored)
        }
    }
}

fn push_projected<'workspace>(
    budget: &dyn Budget,
    workspace: &mut Workspace<'workspace>,
    pending: &mut Stack<ProjectStep<'workspace>>,
    parent: ProjectStep<'workspace>,
    child: ProjectedChild<'workspace, '_>,
) -> Result<(), CompilerError> {
    let mut reverse_path = parent.reverse_path;
    for projection in child.projections {
        budget.work(1)?;
        reverse_path = workspace.path_prepend(budget, *projection, reverse_path)?;
    }
    let (reverse_moved, moved_depth) = match (parent.moved_depth, child.moved_field) {
        (Some(depth), Some(field)) => {
            let depth = depth
                .checked_add(1)
                .ok_or_else(|| budget.overflow_error())?;
            let path =
                workspace.path_prepend(budget, Projection::Field(field), parent.reverse_moved)?;
            (path, Some(depth))
        }
        _ => (None, None),
    };
    pending.push(
        budget,
        ProjectStep {
            ty: child.ty,
            reverse_path,
            active: parent.active,
            reverse_moved,
            moved_depth,
        },
    )
}

fn instantiate_field<'workspace>(
    budget: &dyn Budget,
    workspace: &mut Workspace<'workspace>,
    parent: TypeRef<'workspace>,
    field: &Ty,
) -> Result<TypeRef<'workspace>, CompilerError> {
    let ty = {
        let parent = workspace.type_ref(parent);
        let (Ty::Struct(_, args) | Ty::Enum(_, args)) = parent else {
            return Err(budget.stop_error(CompilerError::Invalidated));
        };
        field.instantiate_in(args, budget)?
    };
    workspace.push_type(budget, ty).map(TypeRef::Stored)
}

fn push_param(
    budget: &dyn Budget,
    params: &mut TransferredVec<u32>,
    param: u32,
) -> Result<(), CompilerError> {
    params.try_push_with(budget, || {
        retire::prepare_transfer::<u32>(budget)?.create(|| param)
    })
}

fn shape_id(
    budget: &dyn Budget,
    workspace: &Workspace<'_>,
    shape: Shape,
) -> Result<usize, CompilerError> {
    let value = match shape {
        Shape::Struct(index) => workspace.struct_shapes.values.get(index),
        Shape::Enum(index) => workspace.enum_shapes.values.get(index),
    };
    value
        .copied()
        .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))
}

fn canonicalize_params(budget: &dyn Budget, params: &mut Vec<u32>) -> Result<(), CompilerError> {
    let count = u64::try_from(params.len()).map_err(|_| budget.overflow_error())?;
    budget.sort(count, 4)?;
    budget.poll()?;
    params.sort_unstable();
    budget.work(count)?;
    budget.poll()?;
    params.dedup();
    Ok(())
}

fn select_child(ty: &Ty, child: Child) -> Option<&Ty> {
    match (ty, child) {
        (
            Ty::List(inner) | Ty::Set(inner) | Ty::Deque(inner) | Ty::Heap(inner) | Ty::Task(inner),
            Child::Inner,
        ) => Some(inner),
        (Ty::Map(key, _), Child::MapKey) => Some(key),
        (Ty::Map(_, value), Child::MapValue) => Some(value),
        (Ty::Tuple(parts), Child::Part(index)) => parts.get(index),
        _ => None,
    }
}
