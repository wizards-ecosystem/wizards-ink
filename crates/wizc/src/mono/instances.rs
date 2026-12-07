use std::collections::HashMap;
use std::rc::Rc;

use crate::check::types::{ConformanceId, FnId, Ty};
use crate::check::world::World;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct InstanceId(pub u32);

/// A function at closed type arguments, or its one erased instance that takes dictionaries.
#[derive(Debug)]
pub struct Instance {
    pub function: FnId,
    /// `None` for the erased instance.
    pub args: Option<Rc<[Ty]>>,
    /// The conformance meeting each of its bounds, every tree in preorder: a conformance, then the
    /// trees for its own bounds; empty for the erased instance.
    pub evidence: Rc<[ConformanceId]>,
    /// The instance that first asked for it.
    parent: Option<InstanceId>,
}

#[derive(Default, Debug)]
pub struct Instances {
    list: Vec<Instance>,
    by_function: HashMap<FnId, Vec<InstanceId>>,
    walked: usize,
}

impl Instances {
    pub fn get(&self, id: InstanceId) -> &Instance {
        &self.list[id.0 as usize]
    }

    pub fn iter(&self) -> impl Iterator<Item = (InstanceId, &Instance)> {
        self.list
            .iter()
            .enumerate()
            .map(|(index, instance)| (InstanceId(index as u32), instance))
    }

    /// The next instance no walk has visited yet.
    pub(super) fn next_unwalked(&mut self) -> Option<InstanceId> {
        (self.walked < self.list.len()).then(|| {
            self.walked += 1;
            InstanceId(self.walked as u32 - 1)
        })
    }

    /// The instance of `function` at `args`, or its erased instance when `args` is `None`. A chain of
    /// instances asking for one at arguments its own earlier instance embeds in grows without end
    /// (polymorphic recursion), so it gets the erased instance instead; embedding is a
    /// well-quasi-order, so every program has finitely many instances ([ADR-0230] item 3).
    pub(super) fn request(
        &mut self,
        world: &World,
        function: FnId,
        args: Option<Vec<Ty>>,
        evidence: Vec<ConformanceId>,
        asking: Option<InstanceId>,
    ) -> InstanceId {
        let args = match args {
            _ if world.fn_info(function).generics == 0 => Some(Vec::new()),
            Some(args) if self.recursive(function, &args, asking) => None,
            args => args,
        };
        let evidence = if args.is_some() { evidence } else { Vec::new() };
        if let Some(&found) = self.by_function.get(&function).and_then(|ids| {
            ids.iter()
                .find(|id| self.list[id.0 as usize].args.as_deref() == args.as_deref())
        }) {
            return found;
        }
        let id = InstanceId(self.list.len() as u32);
        self.list.push(Instance {
            function,
            args: args.map(Rc::from),
            evidence: evidence.into(),
            parent: asking,
        });
        self.by_function.entry(function).or_default().push(id);
        id
    }

    fn recursive(&self, function: FnId, args: &[Ty], asking: Option<InstanceId>) -> bool {
        let mut chain = asking;
        while let Some(id) = chain {
            let instance = self.get(id);
            if instance.function == function
                && let Some(earlier) = &instance.args
                && earlier
                    .iter()
                    .zip(args)
                    .all(|(small, big)| embeds(small, big))
            {
                return true;
            }
            chain = instance.parent;
        }
        false
    }
}

fn same_head(left: &Ty, right: &Ty) -> bool {
    match (left, right) {
        (Ty::Struct(left, _), Ty::Struct(right, _)) => left == right,
        (Ty::Enum(left, _), Ty::Enum(right, _)) => left == right,
        (Ty::Fn(_, _, left), Ty::Fn(_, _, right)) => left == right,
        (Ty::Fixed(left), Ty::Fixed(right)) => left == right,
        (Ty::Raw(left), Ty::Raw(right)) => left == right,
        (Ty::Param(left), Ty::Param(right)) | (Ty::Var(left), Ty::Var(right)) => left == right,
        _ => std::mem::discriminant(left) == std::mem::discriminant(right),
    }
}

/// Homeomorphic embedding: `small` is `big` with nodes taken out (Kruskal's well-quasi-order).
fn embeds(small: &Ty, big: &Ty) -> bool {
    (same_head(small, big) && {
        let mut rest = big.children();
        small
            .children()
            .all(|part| rest.any(|candidate| embeds(part, candidate)))
    }) || big.children().any(|child| embeds(small, child))
}

/// Whether a type names no type parameter or inference variable.
pub(super) fn closed(ty: &Ty) -> bool {
    !matches!(ty, Ty::Param(_) | Ty::Var(_)) && ty.children().all(closed)
}

/// Binds the type parameters of `pattern` so it is `ty`; false when they cannot be.
pub(super) fn bind(pattern: &Ty, ty: &Ty, bound: &mut [Option<Ty>]) -> bool {
    if let Ty::Param(index) = pattern {
        return match bound.get_mut(*index as usize) {
            Some(Some(already)) => already == ty,
            Some(slot) => {
                *slot = Some(ty.clone());
                true
            }
            None => false,
        };
    }
    let arity = |ty: &Ty| match ty {
        Ty::Tuple(items) => items.len(),
        Ty::Fn(params, ..) => params.len(),
        _ => 0,
    };
    let same = match (pattern, ty) {
        (Ty::Fn(..), Ty::Fn(..)) => true,
        _ => same_head(pattern, ty),
    };
    same && arity(pattern) == arity(ty) && pattern.children().count() == ty.children().count() && {
        pattern
            .children()
            .zip(ty.children())
            .all(|(pattern, ty)| bind(pattern, ty, bound))
    }
}
