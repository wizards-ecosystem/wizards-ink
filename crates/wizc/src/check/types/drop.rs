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
        let mut ancestors = Ty::Error;
        loop {
            if descend(&mut current, &mut ancestors) {
                continue;
            }
            current = Ty::Error;
            if !resume(&mut current, &mut ancestors) {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::ExprId;
    use crate::check::ModuleTables;
    use crate::check::types::{EnumId, StructId};
    use crate::check::world::World;

    fn mixed(depth: usize) -> Ty {
        let mut ty = Ty::Int;
        for level in 0..depth {
            ty = match level % 12 {
                0 => Ty::List(Box::new(ty)),
                1 => Ty::Tuple(vec![Ty::Str, ty, Ty::Bool]),
                2 => Ty::Map(Box::new(Ty::Int), Box::new(ty)),
                3 => Ty::Set(Box::new(ty)),
                4 => Ty::Deque(Box::new(ty)),
                5 => Ty::Heap(Box::new(ty)),
                6 => Ty::Fn(
                    vec![Ty::Float, ty],
                    Box::new(Ty::unit()),
                    crate::check::types::Row::free(),
                ),
                7 => Ty::Task(Box::new(ty)),
                8 => Ty::Chan(Box::new(ty)),
                9 => Ty::Struct(StructId(0), vec![ty, Ty::Param(0)]),
                10 => Ty::Enum(EnumId(0), vec![Ty::Var(0), ty]),
                _ => Ty::Fn(
                    vec![Ty::Bool],
                    Box::new(ty),
                    crate::check::types::Row::free(),
                ),
            };
        }
        ty
    }

    #[test]
    fn mixed_public_types_drop_implicitly_on_the_default_stack() {
        std::thread::spawn(|| {
            let _ty = mixed(100_000);
            let _wide = Ty::Tuple((0..20_000).map(|_| mixed(8)).collect());
        })
        .join()
        .expect("owned type destruction uses the ordinary thread stack");
    }

    fn populated() -> (World, ModuleTables) {
        let mut world = World::new();
        world.builtins[0].params.push(mixed(20_000));
        world.builtins[0].ret = mixed(20_000);
        world.structs[world.range.0 as usize]
            .fields
            .push(("nested".to_string(), mixed(20_000)));
        let mut tables = ModuleTables::default();
        tables.expr_tys.insert(ExprId(0), mixed(20_000));
        tables.call_type_args.insert(ExprId(1), vec![mixed(20_000)]);
        (world, tables)
    }

    #[test]
    fn public_type_owners_drop_implicitly_on_the_default_stack() {
        std::thread::spawn(|| {
            let (_world, _tables) = populated();
        })
        .join()
        .expect("World and ModuleTables drop their owned types iteratively");
    }

    #[test]
    fn implicit_type_destruction_also_completes_during_unwind() {
        std::thread::spawn(|| {
            let result = std::panic::catch_unwind(|| {
                let (_world, _tables) = populated();
                let _ty = mixed(100_000);
                panic!("unwind with owned public types");
            });
            assert!(result.is_err());
        })
        .join()
        .expect("type destruction preserves unwinding on the ordinary stack");
    }
}
