use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use crate::check::types::{ConformanceId, Ty};
use crate::check::world::World;
use wizir::ids::FnId;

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
    /// How many calls away from a root it is at the least.
    layer: u32,
    /// The instances one layer up that ask for it.
    parents: Vec<InstanceId>,
}

#[derive(Default, Debug)]
pub struct Instances {
    list: Vec<Instance>,
    by_function: HashMap<FnId, Vec<InstanceId>>,
    walked: usize,
    /// The layer of what a root asks for.
    root: u32,
    /// The generic instances on every shortest chain of callers down to the one asking.
    callers: Option<(InstanceId, Rc<[InstanceId]>)>,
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

    /// Puts what the next roots ask for below every instance there is.
    pub(super) fn begin_roots(&mut self) {
        self.root = self.list.last().map_or(0, |last| last.layer + 1);
    }

    /// The next instance no walk has visited yet, layer by layer.
    pub(super) fn next_unwalked(&mut self) -> Option<InstanceId> {
        (self.walked < self.list.len()).then(|| {
            self.walked += 1;
            InstanceId(self.walked as u32 - 1)
        })
    }

    /// The instance of `function` at `args`, or its erased instance when `args` is `None`. A chain of
    /// instances that asks for one at arguments an earlier link embeds in, and that no link has, grows
    /// without end (polymorphic recursion), so it gets the erased instance instead; embedding is a
    /// well-quasi-order, so every program has finitely many instances ([ADR-0230] item 3). The chains
    /// are the shortest ones, complete before their layer asks, so the order within a layer is no matter.
    pub(super) fn request(
        &mut self,
        world: &World,
        function: FnId,
        args: Option<Vec<Ty>>,
        evidence: Vec<ConformanceId>,
        asking: Option<InstanceId>,
    ) -> InstanceId {
        let mut args = if world.fn_info(function).generics == 0 {
            Some(Vec::new())
        } else {
            args
        };
        if args
            .as_ref()
            .is_some_and(|args| self.grows(function, args, asking))
        {
            args = None;
        }
        let known = self.by_function.get(&function).and_then(|ids| {
            ids.iter()
                .copied()
                .find(|&id| self.get(id).args.as_deref() == args.as_deref())
        });
        let layer = asking.map_or(self.root, |id| self.get(id).layer + 1);
        if let Some(found) = known {
            let instance = &mut self.list[found.0 as usize];
            if let Some(asking) = asking
                && instance.layer == layer
                && instance.parents.last() != Some(&asking)
            {
                instance.parents.push(asking);
            }
            return found;
        }
        let evidence = if args.is_some() { evidence } else { Vec::new() };
        let id = InstanceId(self.list.len() as u32);
        self.list.push(Instance {
            function,
            args: args.map(Rc::from),
            evidence: evidence.into(),
            layer,
            parents: asking.into_iter().collect(),
        });
        self.by_function.entry(function).or_default().push(id);
        id
    }

    fn grows(&mut self, function: FnId, args: &[Ty], asking: Option<InstanceId>) -> bool {
        let Some(asking) = asking else {
            return false;
        };
        if args.is_empty() || !self.by_function.contains_key(&function) {
            return false;
        }
        let callers = self.callers(asking);
        let mut grows = false;
        for instance in callers.iter().map(|&id| self.get(id)) {
            if instance.function == function
                && let Some(earlier) = &instance.args
            {
                if **earlier == *args {
                    return false;
                }
                grows |= earlier
                    .iter()
                    .zip(args)
                    .all(|(small, big)| embeds(small, big));
            }
        }
        grows
    }

    fn callers(&mut self, asking: InstanceId) -> Rc<[InstanceId]> {
        if let Some((of, callers)) = &self.callers
            && *of == asking
        {
            return Rc::clone(callers);
        }
        let mut pending = vec![asking];
        let mut seen = HashSet::new();
        let mut found = Vec::new();
        while let Some(id) = pending.pop() {
            if seen.insert(id) {
                let instance = self.get(id);
                pending.extend(&instance.parents);
                if instance.args.as_ref().is_some_and(|args| !args.is_empty()) {
                    found.push(id);
                }
            }
        }
        let callers: Rc<[InstanceId]> = found.into();
        self.callers = Some((asking, Rc::clone(&callers)));
        callers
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
/// Decided once per pair of nodes, children before parents, so it costs `|small| * |big|`.
fn embeds(small: &Ty, big: &Ty) -> bool {
    let (small, big) = (nodes(small), nodes(big));
    let width = big.len();
    let mut embedded = vec![false; small.len() * width];
    for (s, (small_ty, small_children)) in small.iter().enumerate().rev() {
        for (b, (big_ty, big_children)) in big.iter().enumerate().rev() {
            let at = |s: usize, b: usize| embedded[s * width + b];
            let mut rest = big_children.iter();
            let holds = (same_head(small_ty, big_ty)
                && small_children
                    .iter()
                    .all(|&part| rest.any(|&candidate| at(part, candidate))))
                || big_children.iter().any(|&child| at(s, child));
            embedded[s * width + b] = holds;
        }
    }
    embedded[0]
}

/// A type's nodes in preorder, each with the positions of its children, which come after it.
fn nodes(ty: &Ty) -> Vec<(&Ty, Vec<usize>)> {
    let mut nodes: Vec<(&Ty, Vec<usize>)> = Vec::new();
    let mut pending = vec![(ty, None)];
    while let Some((ty, parent)) = pending.pop() {
        let index = nodes.len();
        if let Some(parent) = parent {
            let (_, children): &mut (&Ty, Vec<usize>) = &mut nodes[parent];
            children.push(index);
        }
        nodes.push((ty, Vec::new()));
        pending.extend(ty.children().rev().map(|child| (child, Some(index))));
    }
    nodes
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
