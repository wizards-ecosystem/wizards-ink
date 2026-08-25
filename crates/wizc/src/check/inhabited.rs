//! Which types can hold a value at all.
//!
//! `struct A { a: A }` is not a size problem — every aggregate is already
//! behind an `Rc` — it is an inhabitation problem: building an `A` needs an
//! `A`, so the program can name the type and never produce one. The check is
//! a least fixed point, and generic parameters make it a fixed point over
//! *functions* rather than booleans: `struct Box<T> { t: T }` is inhabited
//! exactly when `T` is, so `struct A { b: Box<A> }` has to come out
//! uninhabited even though `Box` on its own is fine.
//!
//! Each definition therefore carries a monotone boolean function of its
//! parameters, kept as minimal DNF: a set of clauses, each the set of
//! parameters that clause needs inhabited. `{}` is false, `{{}}` is true.
//! Minimal DNF is canonical for monotone functions, so equality is logical
//! equality and iteration from false terminates.

use std::collections::{BTreeSet, HashSet};

use crate::diagnostics::{Applicability, Diagnostic};

use super::types::{EnumId, StructId, Ty};
use super::world::{STD_MODULES, World};

type Clause = BTreeSet<u32>;

#[derive(Clone, PartialEq, Eq, Debug)]
struct Formula(BTreeSet<Clause>);

impl Formula {
    fn never() -> Formula {
        Formula(BTreeSet::new())
    }

    fn always() -> Formula {
        Formula(BTreeSet::from([Clause::new()]))
    }

    fn param(index: u32) -> Formula {
        Formula(BTreeSet::from([Clause::from([index])]))
    }

    fn is_never(&self) -> bool {
        self.0.is_empty()
    }

    /// Drops every clause another one implies: `a or (a and b)` is `a`.
    fn minimal(clauses: BTreeSet<Clause>) -> Formula {
        let kept = clauses
            .iter()
            .filter(|c| !clauses.iter().any(|o| o != *c && o.is_subset(c)))
            .cloned()
            .collect();
        Formula(kept)
    }

    fn or(self, other: Formula) -> Formula {
        Formula::minimal(self.0.union(&other.0).cloned().collect())
    }

    fn and(self, other: Formula) -> Formula {
        let mut clauses = BTreeSet::new();
        for a in &self.0 {
            for b in &other.0 {
                clauses.insert(a.union(b).copied().collect());
            }
        }
        Formula::minimal(clauses)
    }

    /// This function applied to arguments: each parameter becomes whatever
    /// was passed for it.
    fn apply(&self, args: &[Formula]) -> Formula {
        let mut result = Formula::never();
        for clause in &self.0 {
            let mut conjunction = Formula::always();
            for index in clause {
                // A parameter with no argument is a use the resolver already
                // reported; treating it as inhabited keeps this pass from
                // reporting the same mistake a second time.
                let arg = args
                    .get(*index as usize)
                    .cloned()
                    .unwrap_or_else(Formula::always);
                conjunction = conjunction.and(arg);
            }
            result = result.or(conjunction);
        }
        result
    }
}

struct Table {
    structs: Vec<Formula>,
    enums: Vec<Formula>,
}

impl Table {
    fn of(&self, ty: &Ty) -> Formula {
        match ty {
            // Anything that can be empty is inhabited whatever it holds,
            // which is why `List<Node>` is how a tree gets written.
            Ty::List(_) | Ty::Map(_, _) | Ty::Chan(_) => Formula::always(),
            // A function value need not be called, and a task handle need not
            // be joined.
            Ty::Fn(_, _) | Ty::Task(_) => Formula::always(),
            Ty::Never => Formula::never(),
            Ty::Tuple(elems) => elems
                .iter()
                .fold(Formula::always(), |acc, t| acc.and(self.of(t))),
            Ty::Struct(id, args) => self.structs[id.0 as usize].apply(&self.args(args)),
            Ty::Enum(id, args) => self.enums[id.0 as usize].apply(&self.args(args)),
            Ty::Param(index) => Formula::param(*index),
            _ => Formula::always(),
        }
    }

    fn args(&self, args: &[Ty]) -> Vec<Formula> {
        args.iter().map(|t| self.of(t)).collect()
    }
}

/// Reports every definition that can never hold a value because it leads back
/// to itself.
pub fn check(world: &World, diagnostics: &mut [Vec<Diagnostic>]) {
    let mut table = Table {
        structs: vec![Formula::never(); world.structs.len()],
        enums: vec![Formula::never(); world.enums.len()],
    };

    loop {
        let mut changed = false;
        for index in 0..table.structs.len() {
            let next = world.structs[index]
                .fields
                .iter()
                .fold(Formula::always(), |acc, (_, ty)| acc.and(table.of(ty)));
            changed |= replace(&mut table.structs[index], next);
        }
        for index in 0..table.enums.len() {
            let next =
                world.enums[index]
                    .variants
                    .iter()
                    .fold(Formula::never(), |acc, (_, payload)| {
                        let variant = payload
                            .iter()
                            .fold(Formula::always(), |acc, ty| acc.and(table.of(ty)));
                        acc.or(variant)
                    });
            changed |= replace(&mut table.enums[index], next);
        }
        if !changed {
            break;
        }
    }

    for index in 0..world.structs.len() {
        let id = Nominal::Struct(StructId(index as u32));
        if !table.structs[index].is_never() || !cyclic(world, id) {
            continue;
        }
        let info = &world.structs[index];
        let Some(slot) = slot(info.module.0, diagnostics.len()) else {
            continue;
        };
        let name = &info.name;
        diagnostics[slot].push(
            Diagnostic::error(
                "unconstructible-type",
                info.name_span,
                format!("`{name}` contains itself, so no value of it can ever be built"),
            )
            .with_fixit(
                format!(
                    "hold it behind something that can be empty: `List<{name}>`, `Map<K, {name}>`, or `Option<{name}>`"
                ),
                Vec::new(),
                Applicability::MaybeIncorrect,
            ),
        );
    }

    for index in 0..world.enums.len() {
        let id = Nominal::Enum(EnumId(index as u32));
        if !table.enums[index].is_never() || !cyclic(world, id) {
            continue;
        }
        let info = &world.enums[index];
        let Some(slot) = slot(info.module.0, diagnostics.len()) else {
            continue;
        };
        let name = &info.name;
        diagnostics[slot].push(
            Diagnostic::error(
                "unconstructible-type",
                info.name_span,
                format!(
                    "every variant of `{name}` leads back to `{name}`, so no value of it can ever be built"
                ),
            )
            .with_fixit(
                format!("give it a variant that does not, since that variant is where a `{name}` starts"),
                Vec::new(),
                Applicability::MaybeIncorrect,
            ),
        );
    }
}

fn replace(slot: &mut Formula, next: Formula) -> bool {
    let changed = *slot != next;
    *slot = next;
    changed
}

fn slot(module: u32, len: usize) -> Option<usize> {
    let slot = (module as usize).checked_sub(STD_MODULES)?;
    (slot < len).then_some(slot)
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Nominal {
    Struct(StructId),
    Enum(EnumId),
}

/// Whether a definition mentions itself, however indirectly.
///
/// An uninhabited type that does not is a deliberate one — an empty `enum`,
/// or a field of one — and saying nothing about those is the difference
/// between reporting a mistake and second-guessing a choice.
fn cyclic(world: &World, from: Nominal) -> bool {
    let mut seen = HashSet::new();
    let mut stack = mentions(world, from);
    while let Some(next) = stack.pop() {
        if next == from {
            return true;
        }
        if seen.insert(next) {
            stack.extend(mentions(world, next));
        }
    }
    false
}

fn mentions(world: &World, of: Nominal) -> Vec<Nominal> {
    let mut found = Vec::new();
    match of {
        Nominal::Struct(id) => {
            for (_, ty) in &world.structs[id.0 as usize].fields {
                walk(ty, &mut found);
            }
        }
        Nominal::Enum(id) => {
            for (_, payload) in &world.enums[id.0 as usize].variants {
                for ty in payload {
                    walk(ty, &mut found);
                }
            }
        }
    }
    found
}

fn walk(ty: &Ty, found: &mut Vec<Nominal>) {
    match ty {
        Ty::Struct(id, args) => {
            found.push(Nominal::Struct(*id));
            args.iter().for_each(|t| walk(t, found));
        }
        Ty::Enum(id, args) => {
            found.push(Nominal::Enum(*id));
            args.iter().for_each(|t| walk(t, found));
        }
        Ty::List(t) | Ty::Task(t) | Ty::Chan(t) => walk(t, found),
        Ty::Map(k, v) => {
            walk(k, found);
            walk(v, found);
        }
        Ty::Tuple(items) => items.iter().for_each(|t| walk(t, found)),
        Ty::Fn(params, ret) => {
            params.iter().for_each(|t| walk(t, found));
            walk(ret, found);
        }
        _ => {}
    }
}
