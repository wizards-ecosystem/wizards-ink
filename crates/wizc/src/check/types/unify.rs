use std::mem::ManuallyDrop;
use std::ptr;

use super::materialize::{Materializer, PrepaidWorkspace, Producer};
use super::walk;
use super::{Ty, Unifier, UnifierStorage};

#[must_use]
pub(super) enum UnifyOutcome {
    Compatible,
    Mismatch(PrepaidMismatch),
}

pub(super) struct PrepaidMismatch {
    left: Ty,
    right: Ty,
}

impl PrepaidMismatch {
    fn new<M: Producer>(materializer: &M, left: Ty, right: Ty) -> Result<Self, M::Error> {
        materializer.nodes(1)?;
        materializer.prepay_retirement(1)?;
        Ok(Self { left, right })
    }

    fn into_pair(self) -> (Ty, Ty) {
        (self.left, self.right)
    }

    fn discard<M: Producer>(self, materializer: &M) -> Result<(), M::Error> {
        let retirement = (|| {
            let left = self.left.retirement_work_for(materializer)?;
            let right = self.right.retirement_work_for(materializer)?;
            let work = materializer.add(1, left)?;
            let work = materializer.add(work, right)?;
            materializer.work(work)?;
            materializer.poll()
        })();
        match retirement {
            Ok(()) => {
                drop(self);
                Ok(())
            }
            Err(error) => {
                let stopped = materializer.poll();
                drop(self);
                stopped?;
                Err(error)
            }
        }
    }
}

impl UnifyOutcome {
    fn publish<M: Materializer>(self, materializer: &M) -> Result<Result<(), (Ty, Ty)>, M::Error> {
        materializer.poll()?;
        match self {
            Self::Compatible => Ok(Ok(())),
            Self::Mismatch(mismatch) => Ok(Err(mismatch.into_pair())),
        }
    }

    pub(super) fn into_compatibility<M: Producer>(
        self,
        materializer: &M,
    ) -> Result<bool, M::Error> {
        materializer.poll()?;
        match self {
            Self::Compatible => Ok(true),
            Self::Mismatch(mismatch) => {
                mismatch.discard(materializer)?;
                Ok(false)
            }
        }
    }
}

pub(super) struct OwnedPair {
    left: Ty,
    right: Ty,
}

enum TyParts {
    Int,
    Float,
    Fixed,
    Raw,
    Bool,
    Str,
    Bytes,
    Never,
    Error,
    Tuple(Vec<Ty>),
    List(Box<Ty>),
    Map(Box<Ty>, Box<Ty>),
    Set(Box<Ty>),
    Deque(Box<Ty>),
    Heap(Box<Ty>),
    Fn(Vec<Ty>, Box<Ty>),
    Task(Box<Ty>),
    Chan(Box<Ty>),
    Struct(Vec<Ty>),
    Enum(Vec<Ty>),
    Param,
    Var,
}

impl TyParts {
    fn take(ty: Ty) -> Self {
        let ty = ManuallyDrop::new(ty);
        // SAFETY: ManuallyDrop suppresses Ty::drop; the selected owning fields
        // are read exactly once and every other field in that variant is Copy.
        unsafe {
            match &*ty {
                Ty::Int => Self::Int,
                Ty::Float => Self::Float,
                Ty::Fixed(_) => Self::Fixed,
                Ty::Raw(_) => Self::Raw,
                Ty::Bool => Self::Bool,
                Ty::Str => Self::Str,
                Ty::Bytes => Self::Bytes,
                Ty::Never => Self::Never,
                Ty::Error => Self::Error,
                Ty::Tuple(items) => Self::Tuple(ptr::read(items)),
                Ty::List(inner) => Self::List(ptr::read(inner)),
                Ty::Map(key, value) => Self::Map(ptr::read(key), ptr::read(value)),
                Ty::Set(inner) => Self::Set(ptr::read(inner)),
                Ty::Deque(inner) => Self::Deque(ptr::read(inner)),
                Ty::Heap(inner) => Self::Heap(ptr::read(inner)),
                Ty::Fn(params, result, row) => {
                    drop(ptr::read(row));
                    Self::Fn(ptr::read(params), ptr::read(result))
                }
                Ty::Task(result) => Self::Task(ptr::read(result)),
                Ty::Chan(inner) => Self::Chan(ptr::read(inner)),
                Ty::Struct(_, args) => Self::Struct(ptr::read(args)),
                Ty::Enum(_, args) => Self::Enum(ptr::read(args)),
                Ty::Param(_) => Self::Param,
                Ty::Var(_) => Self::Var,
            }
        }
    }
}

impl Unifier {
    pub(super) fn unify_with<M: Producer>(
        &mut self,
        left: &Ty,
        right: &Ty,
        materializer: &M,
        storage: &UnifierStorage,
    ) -> Result<Result<(), (Ty, Ty)>, M::Error> {
        self.unify_owned_with(left, right, materializer, storage)?
            .publish(materializer)
    }

    pub(super) fn unify_owned_with<M: Producer>(
        &mut self,
        left: &Ty,
        right: &Ty,
        materializer: &M,
        storage: &UnifierStorage,
    ) -> Result<UnifyOutcome, M::Error> {
        let left = self.shallow_with(left, materializer)?;
        let right = self.shallow_with(right, materializer)?;
        materializer.work(2)?;

        // A variable meeting an error type settles to it: the error was reported
        // where it arose, and nothing the variable feeds reports it again.
        if let (Ty::Var(var), Ty::Error) | (Ty::Error, Ty::Var(var)) = (&left, &right) {
            let var = *var;
            retire_shells(materializer, 1)?;
            self.set_with(var, Some(Ty::Error), materializer, storage)?;
            return Ok(UnifyOutcome::Compatible);
        }
        if matches!(left, Ty::Error | Ty::Never) || matches!(right, Ty::Error | Ty::Never) {
            retire_whole_pair(materializer, left, right)?;
            return Ok(UnifyOutcome::Compatible);
        }
        if matches!((&left, &right), (Ty::Var(x), Ty::Var(y)) if x == y)
            || matches!(
                (&left, &right),
                (Ty::Int, Ty::Int)
                    | (Ty::Float, Ty::Float)
                    | (Ty::Bool, Ty::Bool)
                    | (Ty::Str, Ty::Str)
                    | (Ty::Bytes, Ty::Bytes)
            )
            || matches!((&left, &right), (Ty::Param(x), Ty::Param(y)) if x == y)
            || matches!((&left, &right), (Ty::Fixed(x), Ty::Fixed(y)) if x == y)
            || matches!((&left, &right), (Ty::Raw(x), Ty::Raw(y)) if x == y)
        {
            retire_shells(materializer, 2)?;
            drop(left);
            drop(right);
            return Ok(UnifyOutcome::Compatible);
        }
        if let Ty::Var(var) = &left {
            let var = *var;
            if self.occurs_with(var, &right, materializer)? {
                return PrepaidMismatch::new(materializer, left, right).map(UnifyOutcome::Mismatch);
            }
            retire_owner(materializer, left)?;
            self.set_with(var, Some(right), materializer, storage)?;
            return Ok(UnifyOutcome::Compatible);
        }
        if let Ty::Var(var) = &right {
            let var = *var;
            if self.occurs_with(var, &left, materializer)? {
                return PrepaidMismatch::new(materializer, left, right).map(UnifyOutcome::Mismatch);
            }
            retire_owner(materializer, right)?;
            self.set_with(var, Some(left), materializer, storage)?;
            return Ok(UnifyOutcome::Compatible);
        }

        let mut pending = PrepaidWorkspace::new_for(materializer)?;
        let result = (|| {
            let left = walk::copy(&left, materializer)?;
            let right = walk::copy(&right, materializer)?;
            pending.frame(materializer, || OwnedPair { left, right })?;
            while !pending.is_empty() {
                materializer.work(3)?;
                let OwnedPair { left, right } = pending
                    .pop(materializer)?
                    .expect("a pending unification pair");
                let left = self.shallow_owned_with(left, materializer)?;
                let right = self.shallow_owned_with(right, materializer)?;
                match (&left, &right) {
                    (Ty::Var(var), Ty::Error) | (Ty::Error, Ty::Var(var)) => {
                        let var = *var;
                        retire_shells(materializer, 1)?;
                        self.set_with(var, Some(Ty::Error), materializer, storage)?;
                    }
                    (Ty::Error | Ty::Never, _) | (_, Ty::Error | Ty::Never) => {
                        retire_whole_pair(materializer, left, right)?;
                    }
                    (Ty::Var(x), Ty::Var(y)) if x == y => {
                        retire_shells(materializer, 2)?;
                        drop(left);
                        drop(right);
                    }
                    (Ty::Var(var), _) => {
                        let var = *var;
                        if self.occurs_with(var, &right, materializer)? {
                            retire_whole_pair(materializer, left, right)?;
                            return Ok(false);
                        }
                        retire_owner(materializer, left)?;
                        self.set_with(var, Some(right), materializer, storage)?;
                    }
                    (_, Ty::Var(var)) => {
                        let var = *var;
                        if self.occurs_with(var, &left, materializer)? {
                            retire_whole_pair(materializer, left, right)?;
                            return Ok(false);
                        }
                        retire_owner(materializer, right)?;
                        self.set_with(var, Some(left), materializer, storage)?;
                    }
                    (Ty::Fixed(x), Ty::Fixed(y)) if x == y => {
                        retire_shells(materializer, 2)?;
                        drop(left);
                        drop(right);
                    }
                    (Ty::Raw(x), Ty::Raw(y)) if x == y => {
                        retire_shells(materializer, 2)?;
                        drop(left);
                        drop(right);
                    }
                    (Ty::Int, Ty::Int)
                    | (Ty::Float, Ty::Float)
                    | (Ty::Bool, Ty::Bool)
                    | (Ty::Str, Ty::Str)
                    | (Ty::Bytes, Ty::Bytes) => {
                        retire_shells(materializer, 2)?;
                        drop(left);
                        drop(right);
                    }
                    (Ty::Param(x), Ty::Param(y)) if x == y => {
                        retire_shells(materializer, 2)?;
                        drop(left);
                        drop(right);
                    }
                    (Ty::Tuple(left_items), Ty::Tuple(right_items))
                        if left_items.len() == right_items.len() =>
                    {
                        retire_shells(materializer, 4)?;
                        let (TyParts::Tuple(left), TyParts::Tuple(right)) =
                            (TyParts::take(left), TyParts::take(right))
                        else {
                            unreachable!("matched tuple types")
                        };
                        schedule_pairs(materializer, &mut pending, left, right)?;
                    }
                    (Ty::List(_), Ty::List(_))
                    | (Ty::Set(_), Ty::Set(_))
                    | (Ty::Deque(_), Ty::Deque(_))
                    | (Ty::Heap(_), Ty::Heap(_))
                    | (Ty::Task(_), Ty::Task(_))
                    | (Ty::Chan(_), Ty::Chan(_)) => {
                        retire_shells(materializer, 4)?;
                        let (left, right) = match (TyParts::take(left), TyParts::take(right)) {
                            (TyParts::List(left), TyParts::List(right))
                            | (TyParts::Set(left), TyParts::Set(right))
                            | (TyParts::Deque(left), TyParts::Deque(right))
                            | (TyParts::Heap(left), TyParts::Heap(right))
                            | (TyParts::Task(left), TyParts::Task(right))
                            | (TyParts::Chan(left), TyParts::Chan(right)) => (left, right),
                            _ => unreachable!("matched unary types"),
                        };
                        pending.frame(materializer, || OwnedPair {
                            left: *left,
                            right: *right,
                        })?;
                    }
                    (Ty::Map(_, _), Ty::Map(_, _)) => {
                        retire_shells(materializer, 6)?;
                        let (
                            TyParts::Map(left_key, left_value),
                            TyParts::Map(right_key, right_value),
                        ) = (TyParts::take(left), TyParts::take(right))
                        else {
                            unreachable!("matched map types")
                        };
                        pending.frame(materializer, || OwnedPair {
                            left: *left_value,
                            right: *right_value,
                        })?;
                        pending.frame(materializer, || OwnedPair {
                            left: *left_key,
                            right: *right_key,
                        })?;
                    }
                    (Ty::Fn(left_params, _, left_row), Ty::Fn(right_params, _, right_row))
                        if left_params.len() == right_params.len() =>
                    {
                        let (left_row, right_row) = (left_row.clone(), right_row.clone());
                        if !self.unify_rows_with(&left_row, &right_row, materializer, storage)? {
                            retire_whole_pair(materializer, left, right)?;
                            return Ok(false);
                        }
                        retire_shells(materializer, 6)?;
                        let (
                            TyParts::Fn(left_params, left_result),
                            TyParts::Fn(right_params, right_result),
                        ) = (TyParts::take(left), TyParts::take(right))
                        else {
                            unreachable!("matched function types")
                        };
                        pending.frame(materializer, || OwnedPair {
                            left: *left_result,
                            right: *right_result,
                        })?;
                        schedule_pairs(materializer, &mut pending, left_params, right_params)?;
                    }
                    (Ty::Struct(left_id, left_args), Ty::Struct(right_id, right_args))
                        if left_id == right_id && left_args.len() == right_args.len() =>
                    {
                        retire_shells(materializer, 4)?;
                        let (TyParts::Struct(left_args), TyParts::Struct(right_args)) =
                            (TyParts::take(left), TyParts::take(right))
                        else {
                            unreachable!("matched struct types")
                        };
                        schedule_pairs(materializer, &mut pending, left_args, right_args)?;
                    }
                    (Ty::Enum(left_id, left_args), Ty::Enum(right_id, right_args))
                        if left_id == right_id && left_args.len() == right_args.len() =>
                    {
                        retire_shells(materializer, 4)?;
                        let (TyParts::Enum(left_args), TyParts::Enum(right_args)) =
                            (TyParts::take(left), TyParts::take(right))
                        else {
                            unreachable!("matched enum types")
                        };
                        schedule_pairs(materializer, &mut pending, left_args, right_args)?;
                    }
                    _ => {
                        retire_whole_pair(materializer, left, right)?;
                        return Ok(false);
                    }
                }
            }
            Ok(true)
        })();
        let result = match result {
            Ok(false) => drain_pending(materializer, &mut pending).map(|()| false),
            result => result,
        };
        let compatible = pending.finish(materializer, result)?;
        if compatible {
            retire_whole_pair(materializer, left, right)?;
            Ok(UnifyOutcome::Compatible)
        } else {
            PrepaidMismatch::new(materializer, left, right).map(UnifyOutcome::Mismatch)
        }
    }

    fn shallow_owned_with<M: Producer>(&self, ty: Ty, materializer: &M) -> Result<Ty, M::Error> {
        if !matches!(ty, Ty::Var(_)) {
            return Ok(ty);
        }
        let shallow = self.shallow_ref_with(&ty, materializer)?;
        if ptr::eq(shallow, &ty) {
            return Ok(ty);
        }
        let shallow = walk::copy(shallow, materializer)?;
        retire_owner(materializer, ty)?;
        Ok(shallow)
    }
}

fn retire_owner<M: Materializer>(materializer: &M, owner: Ty) -> Result<(), M::Error> {
    materializer.work(1)?;
    materializer.poll()?;
    drop(owner);
    Ok(())
}

fn retire_shells<M: Materializer>(materializer: &M, work: usize) -> Result<(), M::Error> {
    materializer.work(work)?;
    materializer.poll()
}

fn retire_whole_pair<M: Producer>(materializer: &M, left: Ty, right: Ty) -> Result<(), M::Error> {
    let retirement = (|| {
        let left = left.retirement_work_for(materializer)?;
        let right = right.retirement_work_for(materializer)?;
        let work = materializer.add(left, right)?;
        materializer.work(work)?;
        materializer.poll()
    })();
    match retirement {
        Ok(()) => {
            drop(left);
            drop(right);
            Ok(())
        }
        Err(error) => {
            let stopped = materializer.poll();
            drop(left);
            drop(right);
            stopped?;
            Err(error)
        }
    }
}

fn drain_pending<M: Producer>(
    materializer: &M,
    pending: &mut PrepaidWorkspace<OwnedPair>,
) -> Result<(), M::Error> {
    while let Some(OwnedPair { left, right }) = pending.pop(materializer)? {
        retire_whole_pair(materializer, left, right)?;
    }
    Ok(())
}

fn schedule_pairs<M: Producer>(
    materializer: &M,
    pending: &mut PrepaidWorkspace<OwnedPair>,
    mut left: Vec<Ty>,
    mut right: Vec<Ty>,
) -> Result<(), M::Error> {
    assert_eq!(left.len(), right.len(), "matched type sequence lengths");
    while let Some(left) = left.pop() {
        materializer.work(2)?;
        let right = right.pop().expect("a pending right type");
        pending.frame(materializer, || OwnedPair { left, right })?;
    }
    Ok(())
}
