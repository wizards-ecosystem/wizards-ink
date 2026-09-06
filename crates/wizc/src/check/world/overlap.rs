use std::collections::HashSet;

use super::*;

type Scoped<'a> = (bool, &'a Ty);
type Bindings<'a> = HashMap<(bool, u32), Scoped<'a>>;

fn settle<'a>(mut here: Scoped<'a>, bound: &Bindings<'a>) -> Scoped<'a> {
    while let Ty::Param(index) = here.1 {
        match bound.get(&(here.0, *index)) {
            Some(next) => here = *next,
            None => break,
        }
    }
    here
}

fn occurs(key: (bool, u32), ty: Scoped<'_>, bound: &Bindings<'_>) -> bool {
    let mut pending = vec![ty];
    let mut seen = HashSet::new();
    while let Some((side, ty)) = pending.pop() {
        if let Ty::Param(index) = ty {
            let variable = (side, *index);
            if variable == key {
                return true;
            }
            if seen.insert(variable)
                && let Some(value) = bound.get(&variable)
            {
                pending.push(*value);
            }
        } else {
            pending.extend(ty.children().rev().map(|child| (side, child)));
        }
    }
    false
}

pub(super) fn overlaps(a: &Ty, b: &Ty) -> bool {
    let mut bound = Bindings::new();
    let mut pending = vec![((true, a), (false, b))];
    while let Some((a, b)) = pending.pop() {
        let (sa, a) = settle(a, &bound);
        let (sb, b) = settle(b, &bound);
        match (a, b) {
            (Ty::Param(i), Ty::Param(j)) if sa == sb && i == j => {}
            (Ty::Param(i), _) => {
                if occurs((sa, *i), (sb, b), &bound) {
                    return false;
                }
                bound.insert((sa, *i), (sb, b));
            }
            (_, Ty::Param(j)) => {
                if occurs((sb, *j), (sa, a), &bound) {
                    return false;
                }
                bound.insert((sb, *j), (sa, a));
            }
            (Ty::Error, _) | (_, Ty::Error) => {}
            (Ty::List(x), Ty::List(y))
            | (Ty::Set(x), Ty::Set(y))
            | (Ty::Deque(x), Ty::Deque(y))
            | (Ty::Heap(x), Ty::Heap(y))
            | (Ty::Task(x), Ty::Task(y))
            | (Ty::Chan(x), Ty::Chan(y)) => pending.push(((sa, x), (sb, y))),
            (Ty::Map(k1, v1), Ty::Map(k2, v2)) => {
                pending.push(((sa, v1), (sb, v2)));
                pending.push(((sa, k1), (sb, k2)));
            }
            (Ty::Tuple(x), Ty::Tuple(y)) if x.len() == y.len() => {
                pending.extend(x.iter().zip(y).rev().map(|(x, y)| ((sa, x), (sb, y))));
            }
            (Ty::Fn(p1, r1), Ty::Fn(p2, r2)) if p1.len() == p2.len() => {
                pending.push(((sa, r1), (sb, r2)));
                pending.extend(p1.iter().zip(p2).rev().map(|(x, y)| ((sa, x), (sb, y))));
            }
            (Ty::Struct(i, x), Ty::Struct(j, y)) if i == j && x.len() == y.len() => {
                pending.extend(x.iter().zip(y).rev().map(|(x, y)| ((sa, x), (sb, y))));
            }
            (Ty::Enum(i, x), Ty::Enum(j, y)) if i == j && x.len() == y.len() => {
                pending.extend(x.iter().zip(y).rev().map(|(x, y)| ((sa, x), (sb, y))));
            }
            _ if a == b => {}
            _ => return false,
        }
    }
    true
}
