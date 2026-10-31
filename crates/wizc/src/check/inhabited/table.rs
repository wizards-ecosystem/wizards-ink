use crate::check::transaction::retire::{add, admit};
use crate::check::types::Ty;
use crate::check::world::World;
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::{Budget, reserve_vec};

use super::formula::Formula;

type Result<T> = std::result::Result<T, CompilerError>;

pub(super) struct Table {
    pub(super) structs: Vec<Formula>,
    pub(super) enums: Vec<Formula>,
}

impl Table {
    pub(super) fn solve(budget: &dyn Budget, world: &World, inhabited: bool) -> Result<Self> {
        budget.work(1)?;
        budget.nodes(1)?;
        let mut table = admit(budget, 3, || Self {
            structs: Vec::new(),
            enums: Vec::new(),
        })?;
        reserve_vec(budget, &mut table.structs, &mut 0, world.structs.len())?;
        for _ in &world.structs {
            budget.work(1)?;
            table.structs.push(if inhabited {
                Formula::always(budget)?
            } else {
                Formula::never(budget)?
            });
        }
        reserve_vec(budget, &mut table.enums, &mut 0, world.enums.len())?;
        for _ in &world.enums {
            budget.work(1)?;
            table.enums.push(if inhabited {
                Formula::always(budget)?
            } else {
                Formula::never(budget)?
            });
        }
        loop {
            budget.work(1)?;
            let mut changed = false;
            for index in 0..table.structs.len() {
                budget.work(1)?;
                let mut next = Formula::always(budget)?;
                for (_, ty) in &world.structs[index].fields {
                    budget.work(1)?;
                    next = next.and(budget, table.of(budget, ty)?)?;
                }
                changed |= replace(budget, &mut table.structs[index], next)?;
            }
            for index in 0..table.enums.len() {
                budget.work(1)?;
                let mut next = Formula::never(budget)?;
                for (_, payload) in &world.enums[index].variants {
                    budget.work(1)?;
                    let mut variant = Formula::always(budget)?;
                    for ty in payload {
                        budget.work(1)?;
                        variant = variant.and(budget, table.of(budget, ty)?)?;
                    }
                    next = next.or(budget, variant)?;
                }
                changed |= replace(budget, &mut table.enums[index], next)?;
            }
            budget.poll()?;
            if !changed {
                return Ok(table);
            }
        }
    }

    pub(super) fn of(&self, budget: &dyn Budget, ty: &Ty) -> Result<Formula> {
        let mut walk = Walk::new(budget)?;
        walk.step(budget, || Step::Enter(ty))?;
        while !walk.pending.is_empty() {
            budget.work(2)?;
            match walk.pending.pop().expect("an inhabitation step") {
                Step::Enter(ty) => {
                    budget.work(1)?;
                    match ty {
                        Ty::Never => walk.value(budget, Formula::never(budget)?)?,
                        Ty::Param(index) => walk.value(budget, Formula::param(budget, *index)?)?,
                        Ty::Tuple(elems) => {
                            let start = walk.values.len();
                            walk.step(budget, || Step::Tuple(start))?;
                            for elem in elems.iter().rev() {
                                walk.step(budget, || Step::Enter(elem))?;
                            }
                        }
                        Ty::Struct(id, args) => {
                            let start = walk.values.len();
                            walk.step(budget, || Step::Apply(&self.structs[id.0 as usize], start))?;
                            for arg in args.iter().rev() {
                                walk.step(budget, || Step::Enter(arg))?;
                            }
                        }
                        Ty::Enum(id, args) => {
                            let start = walk.values.len();
                            walk.step(budget, || Step::Apply(&self.enums[id.0 as usize], start))?;
                            for arg in args.iter().rev() {
                                walk.step(budget, || Step::Enter(arg))?;
                            }
                        }
                        _ => walk.value(budget, Formula::always(budget)?)?,
                    }
                }
                Step::Tuple(start) => {
                    let mut result = Formula::always(budget)?;
                    budget.work(1)?;
                    let mut values = walk.values.drain(start..);
                    while !values.as_slice().is_empty() {
                        budget.work(1)?;
                        result = result.and(budget, values.next().expect("a tuple formula"))?;
                    }
                    drop(values);
                    walk.value(budget, result)?;
                }
                Step::Apply(formula, start) => {
                    let result = formula.apply(budget, &walk.values[start..])?;
                    let mut retirement = 0;
                    for value in &walk.values[start..] {
                        retirement = add(budget, retirement, value.retirement(budget)?)?;
                    }
                    budget.work(retirement)?;
                    budget.work(1)?;
                    walk.values.truncate(start);
                    walk.value(budget, result)?;
                }
            }
        }
        budget.work(3)?;
        budget.poll()?;
        assert_eq!(walk.values.len(), 1);
        Ok(walk.values.pop().expect("an inhabitation formula"))
    }

    pub(super) fn prepare_drop(&self, budget: &dyn Budget) -> Result<()> {
        budget.work(3)?;
        let mut retirement = 3;
        for formula in self.structs.iter().chain(&self.enums) {
            retirement = add(budget, retirement, formula.retirement(budget)?)?;
        }
        budget.work(retirement)
    }
}

fn replace(budget: &dyn Budget, slot: &mut Formula, next: Formula) -> Result<bool> {
    let changed = !slot.equal(budget, &next)?;
    slot.prepare_drop(budget)?;
    budget.work(1)?;
    *slot = next;
    Ok(changed)
}

enum Step<'ty> {
    Enter(&'ty Ty),
    Tuple(usize),
    Apply(&'ty Formula, usize),
}

#[derive(Default)]
struct Walk<'pending> {
    pending: Vec<Step<'pending>>,
    pending_capacity: u64,
    values: Vec<Formula>,
    value_capacity: u64,
}

impl<'pending> Walk<'pending> {
    fn new(budget: &dyn Budget) -> Result<Self> {
        budget.work(1)?;
        budget.nodes(1)?;
        admit(budget, 3, Self::default)
    }

    fn step(&mut self, budget: &dyn Budget, make: impl FnOnce() -> Step<'pending>) -> Result<()> {
        budget.work(1)?;
        budget.nodes(1)?;
        let required = self
            .pending
            .len()
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        reserve_vec(
            budget,
            &mut self.pending,
            &mut self.pending_capacity,
            required,
        )?;
        self.pending.push(admit(budget, 1, make)?);
        Ok(())
    }

    fn value(&mut self, budget: &dyn Budget, value: Formula) -> Result<()> {
        budget.work(1)?;
        let required = self
            .values
            .len()
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        reserve_vec(budget, &mut self.values, &mut self.value_capacity, required)?;
        self.values.push(value);
        Ok(())
    }
}
