use std::mem;

use super::Ty;

fn empty(ty: &Ty) -> bool {
    match ty {
        Ty::Tuple(items) | Ty::Struct(_, items) | Ty::Enum(_, items) => items.is_empty(),
        Ty::List(inner)
        | Ty::Set(inner)
        | Ty::Deque(inner)
        | Ty::Heap(inner)
        | Ty::Task(inner)
        | Ty::Chan(inner) => matches!(**inner, Ty::Error),
        Ty::Map(key, value) => matches!(**key, Ty::Error) && matches!(**value, Ty::Error),
        Ty::Fn(params, result, _) => params.is_empty() && matches!(**result, Ty::Error),
        Ty::Int
        | Ty::Float
        | Ty::Fixed(_)
        | Ty::Raw(_)
        | Ty::Bool
        | Ty::Str
        | Ty::Bytes
        | Ty::Never
        | Ty::Error
        | Ty::Param(_)
        | Ty::Var(_) => true,
    }
}

fn descend(current: &mut Ty, ancestors: &mut Ty) -> bool {
    if empty(current) {
        return false;
    }
    // A vacated child slot stores the older ancestry without allocating.
    let slot = match current {
        Ty::Tuple(items) | Ty::Struct(_, items) | Ty::Enum(_, items) => {
            items.last_mut().expect("a nonempty type sequence")
        }
        Ty::List(inner)
        | Ty::Set(inner)
        | Ty::Deque(inner)
        | Ty::Heap(inner)
        | Ty::Task(inner)
        | Ty::Chan(inner)
        | Ty::Map(inner, _)
        | Ty::Fn(_, inner, _) => inner.as_mut(),
        _ => unreachable!("a type with children"),
    };
    let child = mem::replace(slot, ancestors.take());
    *ancestors = current.take();
    *current = child;
    true
}

fn resume(current: &mut Ty, ancestors: &mut Ty) -> bool {
    loop {
        let older = match ancestors {
            Ty::Tuple(items) | Ty::Struct(_, items) | Ty::Enum(_, items) => {
                let older = items.pop().expect("a retained ancestry slot");
                if let Some(sibling) = items.last_mut() {
                    *current = mem::replace(sibling, older);
                    return true;
                }
                older
            }
            Ty::Map(key, value) => {
                if !matches!(**value, Ty::Error) {
                    *current = value.take();
                    return true;
                }
                key.take()
            }
            Ty::Fn(params, result, _) => {
                if let Some(sibling) = params.pop() {
                    *current = sibling;
                    return true;
                }
                result.take()
            }
            Ty::List(inner)
            | Ty::Set(inner)
            | Ty::Deque(inner)
            | Ty::Heap(inner)
            | Ty::Task(inner)
            | Ty::Chan(inner) => inner.take(),
            Ty::Error => return false,
            _ => unreachable!("a retained type ancestor"),
        };
        // The finished frame contains only empty containers and Error leaves.
        *ancestors = older;
    }
}

impl Drop for Ty {
    fn drop(&mut self) {
        if empty(self) {
            return;
        }
        let mut current = self.take();
        let mut ancestors = Self::Error;
        loop {
            if descend(&mut current, &mut ancestors) {
                continue;
            }
            current = Self::Error;
            if !resume(&mut current, &mut ancestors) {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests;
