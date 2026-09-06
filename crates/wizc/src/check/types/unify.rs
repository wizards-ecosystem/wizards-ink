use super::materialize::Materializer;
use super::walk;
use super::{Ty, Unifier, UnifierStorage};

impl Unifier {
    pub(super) fn unify_with<M: Materializer>(
        &mut self,
        left: &Ty,
        right: &Ty,
        materializer: &M,
        storage: &UnifierStorage,
    ) -> Result<Result<(), (Ty, Ty)>, M::Error> {
        let left = self.shallow_with(left, materializer)?;
        let right = self.shallow_with(right, materializer)?;
        materializer.work(2)?;
        let originals = match (left, right) {
            (Ty::Error | Ty::Never, _) | (_, Ty::Error | Ty::Never) => return Ok(Ok(())),
            (Ty::Var(x), Ty::Var(y)) if x == y => return Ok(Ok(())),
            (Ty::Var(var), ty) | (ty, Ty::Var(var)) => {
                return self.bind_with(var, ty, materializer, storage);
            }
            (Ty::Int, Ty::Int)
            | (Ty::Float, Ty::Float)
            | (Ty::Bool, Ty::Bool)
            | (Ty::Str, Ty::Str) => return Ok(Ok(())),
            (Ty::Param(x), Ty::Param(y)) if x == y => return Ok(Ok(())),
            pair => pair,
        };
        let mut pending = Vec::new();
        let mut capacity = 0;
        let left = walk::copy(&originals.0, materializer)?;
        let right = walk::copy(&originals.1, materializer)?;
        materializer.frame(&mut pending, &mut capacity, || (left, right))?;
        while !pending.is_empty() {
            materializer.work(3)?;
            let (left, right) = pending.pop().expect("a pending unification pair");
            let mut left = if matches!(left, Ty::Var(_)) {
                self.shallow_with(&left, materializer)?
            } else {
                left
            };
            let mut right = if matches!(right, Ty::Var(_)) {
                self.shallow_with(&right, materializer)?
            } else {
                right
            };
            let compatible = match (&mut left, &mut right) {
                (Ty::Error | Ty::Never, _) | (_, Ty::Error | Ty::Never) => true,
                (Ty::Var(x), Ty::Var(y)) if x == y => true,
                (Ty::Var(var), ty) | (ty, Ty::Var(var)) => self
                    .bind_with(*var, ty.take(), materializer, storage)?
                    .is_ok(),
                (Ty::Int, Ty::Int)
                | (Ty::Float, Ty::Float)
                | (Ty::Bool, Ty::Bool)
                | (Ty::Str, Ty::Str) => true,
                (Ty::Param(x), Ty::Param(y)) if x == y => true,
                (Ty::Tuple(xs), Ty::Tuple(ys)) if xs.len() == ys.len() => {
                    schedule_pairs(
                        materializer,
                        &mut pending,
                        &mut capacity,
                        std::mem::take(xs),
                        std::mem::take(ys),
                    )?;
                    true
                }
                (Ty::List(x), Ty::List(y))
                | (Ty::Set(x), Ty::Set(y))
                | (Ty::Deque(x), Ty::Deque(y))
                | (Ty::Heap(x), Ty::Heap(y))
                | (Ty::Task(x), Ty::Task(y))
                | (Ty::Chan(x), Ty::Chan(y)) => {
                    materializer.frame(&mut pending, &mut capacity, || (x.take(), y.take()))?;
                    true
                }
                (Ty::Map(xk, xv), Ty::Map(yk, yv)) => {
                    materializer.frame(&mut pending, &mut capacity, || (xv.take(), yv.take()))?;
                    materializer.frame(&mut pending, &mut capacity, || (xk.take(), yk.take()))?;
                    true
                }
                (Ty::Fn(xp, xr), Ty::Fn(yp, yr)) if xp.len() == yp.len() => {
                    materializer.frame(&mut pending, &mut capacity, || (xr.take(), yr.take()))?;
                    schedule_pairs(
                        materializer,
                        &mut pending,
                        &mut capacity,
                        std::mem::take(xp),
                        std::mem::take(yp),
                    )?;
                    true
                }
                (Ty::Struct(x, xa), Ty::Struct(y, ya)) if x == y => {
                    schedule_pairs(
                        materializer,
                        &mut pending,
                        &mut capacity,
                        std::mem::take(xa),
                        std::mem::take(ya),
                    )?;
                    true
                }
                (Ty::Enum(x, xa), Ty::Enum(y, ya)) if x == y => {
                    schedule_pairs(
                        materializer,
                        &mut pending,
                        &mut capacity,
                        std::mem::take(xa),
                        std::mem::take(ya),
                    )?;
                    true
                }
                _ => false,
            };
            if !compatible {
                return Ok(Err(originals));
            }
        }
        Ok(Ok(()))
    }

    fn bind_with<M: Materializer>(
        &mut self,
        var: u32,
        ty: Ty,
        materializer: &M,
        storage: &UnifierStorage,
    ) -> Result<Result<(), (Ty, Ty)>, M::Error> {
        if self.occurs_with(var, &ty, materializer)? {
            materializer.nodes(1)?;
            return Ok(Err((Ty::Var(var), ty)));
        }
        self.set_with(var, Some(ty), materializer, storage)?;
        Ok(Ok(()))
    }
}

fn schedule_pairs<M: Materializer>(
    materializer: &M,
    pending: &mut Vec<(Ty, Ty)>,
    capacity: &mut u64,
    left: Vec<Ty>,
    right: Vec<Ty>,
) -> Result<(), M::Error> {
    materializer.work(left.len().abs_diff(right.len()))?;
    for pair in left.into_iter().zip(right).rev() {
        materializer.work(2)?;
        materializer.frame(pending, capacity, || pair)?;
    }
    Ok(())
}
