use crate::check::types::Ty;
use crate::check::types::materialize::Materializer;
use crate::check::world::World;

use super::formula::{Key, Ordered};
use super::policy::Policy;
use super::solver::Table;
use super::{Trait, TraitSet};
use crate::check::types::materialize::Producer;

enum Node<'a> {
    Borrowed(&'a Ty),
    Owned(Ty),
}

enum Next<'a> {
    Child(Node<'a>),
    Leaf(Ty),
}

enum Selected {
    Child(usize),
    Materialized(Ty),
    Leaf,
}

#[derive(Clone, Copy)]
struct NominalKey {
    is_struct: bool,
    index: u32,
}

impl Key for NominalKey {
    const RETIREMENT_WORK: usize = 3;

    fn compare<M: Materializer>(
        &self,
        other: &Self,
        meter: &M,
    ) -> Result<std::cmp::Ordering, M::Error> {
        meter.work(1)?;
        match self.is_struct.cmp(&other.is_struct) {
            std::cmp::Ordering::Equal => {
                meter.work(1)?;
                Ok(self.index.cmp(&other.index))
            }
            order => Ok(order),
        }
    }
}

pub(super) fn find<M: Policy>(
    world: &World,
    table: &Table,
    ty: &Ty,
    bounds: &[TraitSet],
    meter: &M,
) -> Result<Option<Ty>, M::Error> {
    if table.holds(ty, bounds, meter)? {
        return Ok(None);
    }
    meter.work(1)?;
    meter.nodes(2)?;
    meter.prepay_retirement(3)?;
    let mut seen = Ordered::new();
    let mut node = Node::borrowed(ty, meter)?;
    loop {
        meter.work(1)?;
        let key = match node.ty() {
            Ty::Struct(id, _) => Some(NominalKey {
                is_struct: true,
                index: id.0,
            }),
            Ty::Enum(id, _) => Some(NominalKey {
                is_struct: false,
                index: id.0,
            }),
            _ => None,
        };
        if let Some(key) = key
            && !seen.insert(key, meter)?
        {
            seen.prepare_drop(meter)?;
            return Ok(Some(node.into_ty(meter)?));
        }
        let next = node.descend(world, table, bounds, meter)?;
        meter.work(1)?;
        match next {
            Next::Child(next) => node = next,
            Next::Leaf(ty) => {
                seen.prepare_drop(meter)?;
                return Ok(Some(ty));
            }
        }
    }
}

impl<'a> Node<'a> {
    fn borrowed<M: Producer>(ty: &'a Ty, meter: &M) -> Result<Self, M::Error> {
        meter.prepay_retirement(1)?;
        Ok(Self::Borrowed(ty))
    }

    fn owned<M: Producer>(ty: Ty, meter: &M) -> Result<Self, M::Error> {
        meter.prepay_retirement(1)?;
        Ok(Self::Owned(ty))
    }

    fn ty(&self) -> &Ty {
        match self {
            Self::Borrowed(ty) => ty,
            Self::Owned(ty) => ty,
        }
    }

    fn into_ty<M: Policy>(self, meter: &M) -> Result<Ty, M::Error> {
        meter.work(2)?;
        match self {
            Self::Borrowed(ty) => meter.copy_ty(ty),
            Self::Owned(ty) => Ok(ty),
        }
    }

    fn descend<M: Policy>(
        self,
        world: &World,
        table: &Table,
        bounds: &[TraitSet],
        meter: &M,
    ) -> Result<Next<'a>, M::Error> {
        let selected = select(self.ty(), world, table, bounds, meter)?;
        meter.work(selected.retirement_work())?;
        match selected {
            Selected::Leaf => Next::leaf(self.into_ty(meter)?, meter),
            Selected::Materialized(next) => {
                if let Self::Owned(ty) = &self {
                    meter.retire_ty(ty)?;
                }
                meter.work(3)?;
                meter.nodes(1)?;
                meter.work(1)?;
                Next::child(Self::owned(next, meter)?, meter)
            }
            Selected::Child(index) => {
                if let Self::Owned(ty) = &self {
                    retire_parent(ty, index, meter)?;
                }
                meter.work(3)?;
                meter.nodes(1)?;
                let next = match self {
                    Self::Borrowed(ty) => Self::borrowed(child(ty, index), meter)?,
                    Self::Owned(mut ty) => {
                        let next = match &mut ty {
                            Ty::List(inner)
                            | Ty::Deque(inner)
                            | Ty::Heap(inner)
                            | Ty::Set(inner) => inner.take(),
                            Ty::Map(key, value) => {
                                if index == 0 {
                                    key.take()
                                } else {
                                    value.take()
                                }
                            }
                            Ty::Tuple(parts) => parts.remove(index),
                            _ => unreachable!("a structural blame child"),
                        };
                        Self::owned(next, meter)?
                    }
                };
                meter.work(1)?;
                Next::child(next, meter)
            }
        }
    }
}

impl<'a> Next<'a> {
    fn child<M: Producer>(node: Node<'a>, meter: &M) -> Result<Self, M::Error> {
        meter.prepay_retirement(1)?;
        Ok(Self::Child(node))
    }

    fn leaf<M: Producer>(ty: Ty, meter: &M) -> Result<Self, M::Error> {
        meter.prepay_retirement(1)?;
        Ok(Self::Leaf(ty))
    }
}

impl Selected {
    fn child<M: Producer>(index: usize, meter: &M) -> Result<Self, M::Error> {
        meter.prepay_retirement(2)?;
        Ok(Self::Child(index))
    }

    fn materialized<M: Producer>(ty: Ty, meter: &M) -> Result<Self, M::Error> {
        meter.prepay_retirement(1)?;
        Ok(Self::Materialized(ty))
    }

    fn leaf<M: Producer>(meter: &M) -> Result<Self, M::Error> {
        meter.prepay_retirement(1)?;
        Ok(Self::Leaf)
    }

    fn retirement_work(&self) -> usize {
        match self {
            Self::Child(_) => 2,
            Self::Materialized(_) | Self::Leaf => 1,
        }
    }
}

fn child(ty: &Ty, index: usize) -> &Ty {
    match ty {
        Ty::List(inner) | Ty::Deque(inner) | Ty::Heap(inner) | Ty::Set(inner) => inner,
        Ty::Map(key, value) => {
            if index == 0 {
                key
            } else {
                value
            }
        }
        Ty::Tuple(parts) => &parts[index],
        _ => unreachable!("a borrowed structural blame child"),
    }
}

fn retire_parent<M: Policy>(ty: &Ty, selected: usize, meter: &M) -> Result<(), M::Error> {
    meter.work(1)?;
    let containers = match ty {
        Ty::Map(..) => 2,
        Ty::Tuple(parts) => {
            meter.work(parts.len() - selected - 1)?;
            1
        }
        _ => 1,
    };
    for (index, child) in ty.children().enumerate() {
        meter.work(1)?;
        if index != selected {
            meter.retire_ty(child)?;
        }
    }
    meter.work(1 + containers)
}

fn select<M: Policy>(
    ty: &Ty,
    world: &World,
    table: &Table,
    bounds: &[TraitSet],
    meter: &M,
) -> Result<Selected, M::Error> {
    meter.work(1)?;
    let fails = |ty: &Ty| table.holds(ty, bounds, meter).map(|holds| !holds);
    let index = match ty {
        Ty::List(_) | Ty::Deque(_) => Some(0),
        Ty::Heap(_) if !matches!(table.wanted, Trait::Ord | Trait::Hash) => Some(0),
        Ty::Heap(inner) => fails(inner)?.then_some(0),
        Ty::Set(_) if table.wanted != Trait::Ord => Some(0),
        Ty::Set(inner) => fails(inner)?.then_some(0),
        Ty::Map(key, _) if table.wanted != Trait::Ord => Some(usize::from(!fails(key)?)),
        Ty::Map(key, value) => {
            if fails(key)? {
                Some(0)
            } else if fails(value)? {
                Some(1)
            } else {
                None
            }
        }
        Ty::Tuple(parts) => {
            let mut selected = None;
            for (index, part) in parts.iter().enumerate() {
                meter.work(1)?;
                if fails(part)? {
                    selected = Some(index);
                    break;
                }
            }
            selected
        }
        Ty::Struct(id, args) => {
            meter.work(1)?;
            let info = world.struct_info(*id);
            if !info.is_opaque || info.module == table.from {
                for (_, field) in &info.fields {
                    meter.work(1)?;
                    let field = meter.instantiate_ty(field, args)?;
                    if fails(&field)? {
                        return Selected::materialized(field, meter);
                    }
                    meter.retire_ty(&field)?;
                }
            }
            None
        }
        Ty::Enum(id, args) => {
            meter.work(1)?;
            let info = world.enum_info(*id);
            if !info.is_opaque || info.module == table.from {
                for (_, payload) in &info.variants {
                    meter.work(1)?;
                    for ty in payload {
                        meter.work(1)?;
                        let ty = meter.instantiate_ty(ty, args)?;
                        if fails(&ty)? {
                            return Selected::materialized(ty, meter);
                        }
                        meter.retire_ty(&ty)?;
                    }
                }
            }
            None
        }
        _ => None,
    };
    match index {
        Some(index) => Selected::child(index, meter),
        None => Selected::leaf(meter),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::types::materialize::Controlled;
    use crate::compiler_control::{CompilerControl, CompilerError, CompilerLimits};

    #[test]
    fn nominal_comparison_charges_the_index_only_after_equal_kinds() {
        let left = NominalKey {
            is_struct: true,
            index: 2,
        };
        for (is_struct, index, work, expected) in [
            (false, 9, 1, std::cmp::Ordering::Greater),
            (true, 3, 2, std::cmp::Ordering::Less),
            (true, 2, 2, std::cmp::Ordering::Equal),
        ] {
            let right = NominalKey { is_struct, index };
            for limit in [work, work - 1] {
                let control = CompilerControl::new(
                    CompilerLimits {
                        work: limit,
                        storage: 0,
                        ..CompilerLimits::V1
                    }
                    .validate()
                    .unwrap(),
                );
                let result = left.compare(&right, &Controlled(&control));
                if limit == work {
                    assert_eq!(result.unwrap(), expected);
                    assert_eq!(control.usage().work, work);
                    assert_eq!(control.usage().storage, 0);
                } else {
                    assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
                }
            }
        }
    }
}
