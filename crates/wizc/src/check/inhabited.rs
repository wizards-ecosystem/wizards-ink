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
//!
//! The same iteration runs twice, from opposite ends. From false, a cycle
//! reads as uninhabited and the answer is the truth. From true, a cycle reads
//! as inhabited and the answer is what the type would be if its recursion
//! bottomed out. A type that is uninhabited both ways is uninhabited for some
//! *other* reason — an empty `enum` in a field, say — which is a deliberate
//! thing and none of this pass's business.

use std::collections::BTreeSet;

use crate::diagnostics::{Applicability, Diagnostic};

use super::types::Ty;
use super::world::{STD_MODULES, World};

type Clause = BTreeSet<u32>;

/// How many clauses a formula may carry before it is widened to "inhabited".
///
/// `and` multiplies clause counts, so k independent either-or fields cost
/// 2^k: sixteen of them took four minutes on a twenty-line file. This is a
/// detector, not a decision procedure — past the bound it declines to
/// conclude, which can only ever miss a type that holds no values, never
/// reject one that does.
const MAX_CLAUSES: usize = 32;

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
        if clauses.len() > MAX_CLAUSES {
            return Formula::always();
        }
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
        // Before the product, not after: the point is not to build it.
        if self.0.len().saturating_mul(other.0.len()) > MAX_CLAUSES {
            return Formula::always();
        }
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
    /// The fixed point reached from `start`.
    ///
    /// From `never` a cycle reads as uninhabited, which is the truth; from
    /// `always` it reads as inhabited, which is what the type would be if the
    /// recursion bottomed out.
    fn solve(world: &World, start: fn() -> Formula) -> Table {
        let mut table = Table {
            structs: vec![start(); world.structs.len()],
            enums: vec![start(); world.enums.len()],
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
                let next = world.enums[index].variants.iter().fold(
                    Formula::never(),
                    |acc, (_, payload)| {
                        let variant = payload
                            .iter()
                            .fold(Formula::always(), |acc, ty| acc.and(table.of(ty)));
                        acc.or(variant)
                    },
                );
                changed |= replace(&mut table.enums[index], next);
            }
            if !changed {
                return table;
            }
        }
    }

    fn of(&self, ty: &Ty) -> Formula {
        enum Step<'a> {
            Enter(&'a Ty),
            Tuple(usize),
            Apply(&'a Formula, usize),
        }
        let mut pending = vec![Step::Enter(ty)];
        let mut values = Vec::new();
        while let Some(step) = pending.pop() {
            match step {
                Step::Enter(Ty::Never) => values.push(Formula::never()),
                Step::Enter(Ty::Param(index)) => values.push(Formula::param(*index)),
                Step::Enter(Ty::Tuple(elems)) => {
                    pending.push(Step::Tuple(values.len()));
                    pending.extend(elems.iter().rev().map(Step::Enter));
                }
                Step::Enter(Ty::Struct(id, args)) => {
                    pending.push(Step::Apply(&self.structs[id.0 as usize], values.len()));
                    pending.extend(args.iter().rev().map(Step::Enter));
                }
                Step::Enter(Ty::Enum(id, args)) => {
                    pending.push(Step::Apply(&self.enums[id.0 as usize], values.len()));
                    pending.extend(args.iter().rev().map(Step::Enter));
                }
                Step::Enter(_) => values.push(Formula::always()),
                Step::Tuple(start) => {
                    let result = values.drain(start..).fold(Formula::always(), Formula::and);
                    values.push(result);
                }
                Step::Apply(formula, start) => {
                    let result = formula.apply(&values[start..]);
                    values.truncate(start);
                    values.push(result);
                }
            }
        }
        values.pop().expect("an inhabitation formula")
    }
}

/// Reports every definition that can never hold a value because it leads back
/// to itself.
pub fn check(world: &World, diagnostics: &mut [Vec<Diagnostic>]) {
    let truth = Table::solve(world, Formula::never);
    let bottomed_out = Table::solve(world, Formula::always);

    for index in 0..world.structs.len() {
        if !blames_recursion(&truth.structs[index], &bottomed_out.structs[index]) {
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
        if !blames_recursion(&truth.enums[index], &bottomed_out.enums[index]) {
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

/// Whether the recursion is what makes this type unbuildable.
///
/// Uninhabited in truth, and inhabited if its cycles bottomed out. A type that
/// is uninhabited *both* ways has some other reason — a field whose type has
/// no values — and that is a deliberate thing to write, so the pass says
/// nothing about it rather than blaming a recursion that was never the
/// problem and offering a fix the type has already applied.
fn blames_recursion(truth: &Formula, bottomed_out: &Formula) -> bool {
    truth.is_never() && !bottomed_out.is_never()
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::types::{EnumId, StructId};

    #[test]
    fn mixed_type_formulas_fit_an_ordinary_stack() {
        std::thread::spawn(|| {
            let table = Table {
                structs: vec![Formula::param(0)],
                enums: vec![Formula::param(0)],
            };
            let mut ty = Ty::Param(7);
            for index in 0..20_000 {
                ty = match index % 3 {
                    0 => Ty::Tuple(vec![ty]),
                    1 => Ty::Struct(StructId(0), vec![ty]),
                    _ => Ty::Enum(EnumId(0), vec![ty]),
                };
            }
            assert_eq!(table.of(&ty), Formula::param(7));
        })
        .join()
        .expect("inhabitation traverses type arguments on the heap");
    }

    #[test]
    fn argument_substitution_and_widening_keep_formula_semantics() {
        let table = Table {
            structs: vec![Formula::param(0).or(Formula::param(1))],
            enums: vec![Formula::param(1)],
        };
        assert_eq!(table.of(&Ty::Tuple(Vec::new())), Formula::always());
        assert_eq!(
            table.of(&Ty::Enum(EnumId(0), Vec::new())),
            Formula::always()
        );
        assert_eq!(
            table.of(&Ty::Enum(EnumId(0), vec![Ty::Never, Ty::Param(3)])),
            Formula::param(3),
        );
        assert_eq!(
            table.of(&Ty::Struct(StructId(0), vec![Ty::Never, Ty::Param(2)])),
            Formula::param(2),
        );
        assert_eq!(
            table.of(&Ty::Fn(vec![Ty::Never], Box::new(Ty::Never))),
            Formula::always(),
        );
        let choices: Vec<Ty> = (0..6)
            .map(|index| {
                Ty::Struct(
                    StructId(0),
                    vec![Ty::Param(index * 2), Ty::Param(index * 2 + 1)],
                )
            })
            .collect();
        assert_eq!(
            table.of(&Ty::Tuple(choices[..5].to_vec())).0.len(),
            MAX_CLAUSES
        );
        assert_eq!(table.of(&Ty::Tuple(choices.clone())), Formula::always());
        let mut impossible = choices;
        impossible.push(Ty::Never);
        assert_eq!(table.of(&Ty::Tuple(impossible)), Formula::never());
    }
}
