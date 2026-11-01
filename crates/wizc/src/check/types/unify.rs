use std::ptr;

use super::materialize::{Materializer, PrepaidWorkspace, Producer};
use super::walk;
use super::{Ty, Unifier, UnifierStorage};

#[must_use]
pub(super) enum UnifyOutcome {
    Compatible,
    Mismatch(PrepaidMismatch),
}

impl UnifyOutcome {
    pub(super) fn into_compatibility<M: Producer>(self, meter: &M) -> Result<bool, M::Error> {
        meter.poll()?;
        match self {
            Self::Compatible => Ok(true),
            Self::Mismatch(mismatch) => {
                mismatch.discard(meter)?;
                Ok(false)
            }
        }
    }

    fn publish<M: Materializer>(self, meter: &M) -> Result<Result<(), (Ty, Ty)>, M::Error> {
        meter.poll()?;
        match self {
            Self::Compatible => Ok(Ok(())),
            Self::Mismatch(mismatch) => Ok(Err(mismatch.into_pair())),
        }
    }
}

pub(super) struct PrepaidMismatch {
    left: Ty,
    right: Ty,
}

impl PrepaidMismatch {
    fn new<M: Producer>(meter: &M, left: Ty, right: Ty) -> Result<Self, M::Error> {
        meter.nodes(1)?;
        meter.prepay_retirement(1)?;
        Ok(Self { left, right })
    }

    fn into_pair(self) -> (Ty, Ty) {
        (self.left, self.right)
    }

    fn discard<M: Producer>(self, meter: &M) -> Result<(), M::Error> {
        let retirement = (|| {
            let left = self.left.retirement_work_with(meter)?;
            let right = self.right.retirement_work_with(meter)?;
            let work = meter.add(1, left)?;
            let work = meter.add(work, right)?;
            meter.work(work)?;
            meter.poll()
        })();
        match retirement {
            Ok(()) => {
                drop(self);
                Ok(())
            }
            Err(error) => {
                let stopped = meter.poll();
                drop(self);
                stopped?;
                Err(error)
            }
        }
    }
}

pub(super) struct OwnedPair {
    left: Ty,
    right: Ty,
}

impl Unifier {
    pub(super) fn unify_with<M: Producer>(
        &mut self,
        left: &Ty,
        right: &Ty,
        meter: &M,
        storage: &UnifierStorage,
    ) -> Result<Result<(), (Ty, Ty)>, M::Error> {
        self.unify_owned_with(left, right, meter, storage)?
            .publish(meter)
    }

    pub(super) fn unify_owned_with<M: Producer>(
        &mut self,
        left: &Ty,
        right: &Ty,
        meter: &M,
        storage: &UnifierStorage,
    ) -> Result<UnifyOutcome, M::Error> {
        let left = self.shallow_with(left, meter)?;
        let right = self.shallow_with(right, meter)?;
        meter.work(2)?;

        // The error was reported where it arose, so nothing the variable feeds reports it again.
        if let (Ty::Var(var), Ty::Error) | (Ty::Error, Ty::Var(var)) = (&left, &right) {
            let var = *var;
            retire_shells(meter, 1)?;
            self.set_with(var, Some(Ty::Error), meter, storage)?;
            return Ok(UnifyOutcome::Compatible);
        }
        if matches!(left, Ty::Error | Ty::Never) || matches!(right, Ty::Error | Ty::Never) {
            retire_whole_pair(meter, left, right)?;
            return Ok(UnifyOutcome::Compatible);
        }
        if matches!((&left, &right), (Ty::Var(x), Ty::Var(y)) if x == y) || same_leaf(&left, &right)
        {
            retire_leaf_pair(meter, left, right)?;
            return Ok(UnifyOutcome::Compatible);
        }
        if let Ty::Var(var) = &left {
            let var = *var;
            if self.occurs_with(var, &right, meter)? {
                return PrepaidMismatch::new(meter, left, right).map(UnifyOutcome::Mismatch);
            }
            retire_owner(meter, left)?;
            self.set_with(var, Some(right), meter, storage)?;
            return Ok(UnifyOutcome::Compatible);
        }
        if let Ty::Var(var) = &right {
            let var = *var;
            if self.occurs_with(var, &left, meter)? {
                return PrepaidMismatch::new(meter, left, right).map(UnifyOutcome::Mismatch);
            }
            retire_owner(meter, right)?;
            self.set_with(var, Some(left), meter, storage)?;
            return Ok(UnifyOutcome::Compatible);
        }

        let mut pending = PrepaidWorkspace::new_with(meter)?;
        let result = self.unify_pending(&left, &right, &mut pending, meter, storage);
        let result = match result {
            Ok(false) => drain_pending(meter, &mut pending).map(|()| false),
            result => result,
        };
        let compatible = pending.finish(meter, result)?;
        if compatible {
            retire_whole_pair(meter, left, right)?;
            Ok(UnifyOutcome::Compatible)
        } else {
            PrepaidMismatch::new(meter, left, right).map(UnifyOutcome::Mismatch)
        }
    }

    fn unify_pending<M: Producer>(
        &mut self,
        left: &Ty,
        right: &Ty,
        pending: &mut PrepaidWorkspace<OwnedPair>,
        meter: &M,
        storage: &UnifierStorage,
    ) -> Result<bool, M::Error> {
        let left = walk::copy(left, meter)?;
        let right = walk::copy(right, meter)?;
        pending.frame(meter, || OwnedPair { left, right })?;
        while !pending.is_empty() {
            meter.work(3)?;
            let OwnedPair { left, right } =
                pending.pop(meter)?.expect("a pending unification pair");
            let left = self.shallow_owned_with(left, meter)?;
            let right = self.shallow_owned_with(right, meter)?;
            if !self.unify_step(left, right, pending, meter, storage)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn shallow_owned_with<M: Producer>(&self, ty: Ty, meter: &M) -> Result<Ty, M::Error> {
        if !matches!(ty, Ty::Var(_)) {
            return Ok(ty);
        }
        let shallow = self.shallow_ref_with(&ty, meter)?;
        if ptr::eq(shallow, &raw const ty) {
            return Ok(ty);
        }
        let shallow = walk::copy(shallow, meter)?;
        retire_owner(meter, ty)?;
        Ok(shallow)
    }

    fn unify_step<M: Producer>(
        &mut self,
        mut left: Ty,
        mut right: Ty,
        pending: &mut PrepaidWorkspace<OwnedPair>,
        meter: &M,
        storage: &UnifierStorage,
    ) -> Result<bool, M::Error> {
        match (&left, &right) {
            (Ty::Var(var), Ty::Error) | (Ty::Error, Ty::Var(var)) => {
                let var = *var;
                retire_shells(meter, 1)?;
                self.set_with(var, Some(Ty::Error), meter, storage)?;
            }
            (Ty::Error | Ty::Never, _) | (_, Ty::Error | Ty::Never) => {
                retire_whole_pair(meter, left, right)?;
            }
            (Ty::Var(x), Ty::Var(y)) if x == y => retire_leaf_pair(meter, left, right)?,
            (Ty::Var(var), _) => {
                let var = *var;
                if self.occurs_with(var, &right, meter)? {
                    retire_whole_pair(meter, left, right)?;
                    return Ok(false);
                }
                retire_owner(meter, left)?;
                self.set_with(var, Some(right), meter, storage)?;
            }
            (_, Ty::Var(var)) => {
                let var = *var;
                if self.occurs_with(var, &left, meter)? {
                    retire_whole_pair(meter, left, right)?;
                    return Ok(false);
                }
                retire_owner(meter, right)?;
                self.set_with(var, Some(left), meter, storage)?;
            }
            _ if same_leaf(&left, &right) => retire_leaf_pair(meter, left, right)?,
            (Ty::Tuple(left_items), Ty::Tuple(right_items))
                if left_items.len() == right_items.len() =>
            {
                schedule_item_pairs(meter, pending, left, right)?;
            }
            (Ty::List(_), Ty::List(_))
            | (Ty::Set(_), Ty::Set(_))
            | (Ty::Deque(_), Ty::Deque(_))
            | (Ty::Heap(_), Ty::Heap(_))
            | (Ty::Task(_), Ty::Task(_))
            | (Ty::Chan(_), Ty::Chan(_)) => schedule_unary_pair(meter, pending, left, right)?,
            (Ty::Map(_, _), Ty::Map(_, _)) => schedule_map_pairs(meter, pending, left, right)?,
            (Ty::Fn(left_params, _, left_row), Ty::Fn(right_params, _, right_row))
                if left_params.len() == right_params.len() =>
            {
                let (left_row, right_row) = (left_row.clone(), right_row.clone());
                if !self.unify_rows_with(&left_row, &right_row, meter, storage)? {
                    retire_whole_pair(meter, left, right)?;
                    return Ok(false);
                }
                retire_shells(meter, 6)?;
                let (Ty::Fn(left_params, left_result, _), Ty::Fn(right_params, right_result, _)) =
                    (&mut left, &mut right)
                else {
                    unreachable!("matched function types")
                };
                pending.frame(meter, || OwnedPair {
                    left: left_result.take(),
                    right: right_result.take(),
                })?;
                schedule_pairs(
                    meter,
                    pending,
                    std::mem::take(left_params),
                    std::mem::take(right_params),
                )?;
            }
            (Ty::Struct(left_id, left_args), Ty::Struct(right_id, right_args))
                if left_id == right_id && left_args.len() == right_args.len() =>
            {
                schedule_item_pairs(meter, pending, left, right)?;
            }
            (Ty::Enum(left_id, left_args), Ty::Enum(right_id, right_args))
                if left_id == right_id && left_args.len() == right_args.len() =>
            {
                schedule_item_pairs(meter, pending, left, right)?;
            }
            _ => {
                retire_whole_pair(meter, left, right)?;
                return Ok(false);
            }
        }
        Ok(true)
    }
}

fn retire_shells<M: Materializer>(meter: &M, work: usize) -> Result<(), M::Error> {
    meter.work(work)?;
    meter.poll()
}

fn retire_whole_pair<M: Producer>(meter: &M, left: Ty, right: Ty) -> Result<(), M::Error> {
    let retirement = (|| {
        let left = left.retirement_work_with(meter)?;
        let right = right.retirement_work_with(meter)?;
        let work = meter.add(left, right)?;
        meter.work(work)?;
        meter.poll()
    })();
    match retirement {
        Ok(()) => {
            drop(left);
            drop(right);
            Ok(())
        }
        Err(error) => {
            let stopped = meter.poll();
            drop(left);
            drop(right);
            stopped?;
            Err(error)
        }
    }
}

fn same_leaf(left: &Ty, right: &Ty) -> bool {
    match (left, right) {
        (Ty::Fixed(left), Ty::Fixed(right)) => left == right,
        (Ty::Raw(left), Ty::Raw(right)) => left == right,
        (Ty::Param(left), Ty::Param(right)) => left == right,
        _ => matches!(
            (left, right),
            (Ty::Int, Ty::Int)
                | (Ty::Float, Ty::Float)
                | (Ty::Bool, Ty::Bool)
                | (Ty::Str, Ty::Str)
                | (Ty::Bytes, Ty::Bytes)
        ),
    }
}

fn retire_leaf_pair<M: Materializer>(meter: &M, left: Ty, right: Ty) -> Result<(), M::Error> {
    retire_shells(meter, 2)?;
    drop(left);
    drop(right);
    Ok(())
}

fn retire_owner<M: Materializer>(meter: &M, owner: Ty) -> Result<(), M::Error> {
    meter.work(1)?;
    meter.poll()?;
    drop(owner);
    Ok(())
}

fn drain_pending<M: Producer>(
    meter: &M,
    pending: &mut PrepaidWorkspace<OwnedPair>,
) -> Result<(), M::Error> {
    while let Some(OwnedPair { left, right }) = pending.pop(meter)? {
        retire_whole_pair(meter, left, right)?;
    }
    Ok(())
}

fn schedule_item_pairs<M: Producer>(
    meter: &M,
    pending: &mut PrepaidWorkspace<OwnedPair>,
    mut left: Ty,
    mut right: Ty,
) -> Result<(), M::Error> {
    retire_shells(meter, 4)?;
    let (left, right) = (take_items(&mut left), take_items(&mut right));
    schedule_pairs(meter, pending, left, right)
}

fn take_items(ty: &mut Ty) -> Vec<Ty> {
    let (Ty::Tuple(items) | Ty::Struct(_, items) | Ty::Enum(_, items)) = ty else {
        unreachable!("matched types with item lists")
    };
    std::mem::take(items)
}

fn schedule_unary_pair<M: Producer>(
    meter: &M,
    pending: &mut PrepaidWorkspace<OwnedPair>,
    mut left: Ty,
    mut right: Ty,
) -> Result<(), M::Error> {
    retire_shells(meter, 4)?;
    pending.frame(meter, || OwnedPair {
        left: take_inner(&mut left),
        right: take_inner(&mut right),
    })?;
    Ok(())
}

fn take_inner(ty: &mut Ty) -> Ty {
    let (Ty::List(inner)
    | Ty::Set(inner)
    | Ty::Deque(inner)
    | Ty::Heap(inner)
    | Ty::Task(inner)
    | Ty::Chan(inner)) = ty
    else {
        unreachable!("matched unary types")
    };
    inner.take()
}

fn schedule_map_pairs<M: Producer>(
    meter: &M,
    pending: &mut PrepaidWorkspace<OwnedPair>,
    mut left: Ty,
    mut right: Ty,
) -> Result<(), M::Error> {
    retire_shells(meter, 6)?;
    let (Ty::Map(left_key, left_value), Ty::Map(right_key, right_value)) = (&mut left, &mut right)
    else {
        unreachable!("matched map types")
    };
    pending.frame(meter, || OwnedPair {
        left: left_value.take(),
        right: right_value.take(),
    })?;
    pending.frame(meter, || OwnedPair {
        left: left_key.take(),
        right: right_key.take(),
    })?;
    Ok(())
}

fn schedule_pairs<M: Producer>(
    meter: &M,
    pending: &mut PrepaidWorkspace<OwnedPair>,
    mut left: Vec<Ty>,
    mut right: Vec<Ty>,
) -> Result<(), M::Error> {
    assert_eq!(left.len(), right.len(), "matched type sequence lengths");
    while let Some(left) = left.pop() {
        meter.work(2)?;
        let right = right.pop().expect("a pending right type");
        pending.frame(meter, || OwnedPair { left, right })?;
    }
    Ok(())
}
