use std::collections::{HashMap, HashSet};

use crate::check::infer::TableStorage;
use crate::check::types::materialize::Producer;
use crate::check::types::materialize::{Controlled, Ordinary, ordinary};
use crate::check::types::{ModuleId, Ty};
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::Budget;
use crate::diagnostics::{Applicability, Diagnostic};

use super::policy::{Policy, with_diagnostic_batch};
use super::{World, bootstrap, joined_text};

type Scoped<'ty> = (bool, &'ty Ty);
type Bindings<'scoped> = HashMap<(bool, u32), Scoped<'scoped>>;

impl World {
    pub fn check_overloads(&self, module_id: ModuleId, diagnostics: &mut Vec<Diagnostic>) {
        ordinary(self.check_overloads_with(&Ordinary, module_id, diagnostics, &()));
    }

    pub(in crate::check) fn check_overloads_in(
        &self,
        budget: &dyn Budget,
        module_id: ModuleId,
        diagnostics: &mut Vec<Diagnostic>,
        storage: &TableStorage,
    ) -> Result<(), CompilerError> {
        self.check_overloads_with(&Controlled(budget), module_id, diagnostics, storage)
    }

    fn check_overloads_with<M: Policy>(
        &self,
        meter: &M,
        module_id: ModuleId,
        diagnostics: &mut Vec<Diagnostic>,
        storage: &M::Diagnostics,
    ) -> Result<(), M::Error> {
        with_diagnostic_batch(meter, diagnostics, storage, |staged| {
            for def in self.module(module_id).values.values() {
                meter.work(1)?;
                let set = def.fns();
                if set.len() < 2 {
                    continue;
                }
                for (position, later) in set.iter().enumerate().skip(1) {
                    meter.work(1)?;
                    for earlier in &set[..position] {
                        meter.work(1)?;
                        let (a, b) = (&self.fns[earlier.0 as usize], &self.fns[later.0 as usize]);
                        // Two functions one block names alike are reported as a duplicate implementation.
                        if a.conformance.is_some() && a.conformance == b.conformance {
                            continue;
                        }
                        let clash = match (a.params.first(), b.params.first()) {
                            (Some(x), Some(y)) => overlaps_with(meter, &x.ty, &y.ty)?,
                            _ => true,
                        };
                        if !clash {
                            continue;
                        }
                        let why = if a.params.is_empty() || b.params.is_empty() {
                            joined_text(
                                meter,
                                &[
                                    "`",
                                    &b.name,
                                    "` is already defined, and takes no parameters",
                                ],
                            )?
                        } else {
                            joined_text(
                                meter,
                                &[
                                    "`",
                                    &b.name,
                                    "` already takes a first parameter this one could also match",
                                ],
                            )?
                        };
                        let other = match (a.params.first(), b.params.first()) {
                            (Some(x), Some(y)) => {
                                let mine = meter.type_text(
                                    &x.ty,
                                    &crate::check::types::WithParams {
                                        names: self,
                                        params: &a.generic_names,
                                    },
                                )?;
                                let theirs = meter.type_text(
                                    &y.ty,
                                    &crate::check::types::WithParams {
                                        names: self,
                                        params: &b.generic_names,
                                    },
                                )?;
                                if meter.text_eq(&mine, &theirs)? {
                                    joined_text(meter, &["this one takes ", &mine, " too"])?
                                } else {
                                    joined_text(
                                        meter,
                                        &[
                                            "this one takes ",
                                            &mine,
                                            ", which ",
                                            &theirs,
                                            " also matches",
                                        ],
                                    )?
                                }
                            }
                            _ => bootstrap::materialize::text(
                                meter,
                                "this one: a name carries several functions only when a first parameter tells them apart",
                            )?,
                        };
                        meter.staged_diagnostic_with_fixit_and_label(
                            staged,
                            "duplicate-name",
                            b.name_span,
                            format_args!("{why}"),
                            format_args!(
                                "two functions share a name only when no single argument fits both"
                            ),
                            Applicability::MaybeIncorrect,
                            a.name_span,
                            format_args!("{other}"),
                        )?;
                    }
                }
            }
            meter.poll()
        })
    }
}

#[cfg(test)]
pub(super) fn overlaps(a: &Ty, b: &Ty) -> bool {
    ordinary(overlaps_with(&Ordinary, a, b))
}

pub(super) fn overlaps_with<M: Producer>(meter: &M, a: &Ty, b: &Ty) -> Result<bool, M::Error> {
    meter.nodes(2)?;
    meter.prepay_retirement(2)?;
    let mut bound = Bindings::new();
    let mut bound_capacity = 0;
    let mut pending = Vec::new();
    let mut pending_capacity = 0;
    meter.grow(&mut pending, &mut pending_capacity, 1)?;
    pending.push(((true, a), (false, b)));
    while !pending.is_empty() {
        meter.work(1)?;
        meter.poll()?;
        let (a, b) = pending.pop().expect("a pending overlap pair");
        let (sa, a) = settle(meter, a, &bound)?;
        let (sb, b) = settle(meter, b, &bound)?;
        match (a, b) {
            (Ty::Param(i), Ty::Param(j)) if sa == sb && i == j => {}
            (Ty::Param(i), _) => {
                if occurs(meter, (sa, *i), (sb, b), &bound)? {
                    meter.poll()?;
                    return Ok(false);
                }
                meter.grow_map(&mut bound, &mut bound_capacity, 1)?;
                bound.insert((sa, *i), (sb, b));
            }
            (_, Ty::Param(j)) => {
                if occurs(meter, (sb, *j), (sa, a), &bound)? {
                    meter.poll()?;
                    return Ok(false);
                }
                meter.grow_map(&mut bound, &mut bound_capacity, 1)?;
                bound.insert((sb, *j), (sa, a));
            }
            (Ty::Error, _) | (_, Ty::Error) => {}
            (Ty::List(x), Ty::List(y))
            | (Ty::Set(x), Ty::Set(y))
            | (Ty::Deque(x), Ty::Deque(y))
            | (Ty::Heap(x), Ty::Heap(y))
            | (Ty::Task(x), Ty::Task(y))
            | (Ty::Chan(x), Ty::Chan(y)) => {
                meter.grow(&mut pending, &mut pending_capacity, 1)?;
                pending.push(((sa, x), (sb, y)));
            }
            (Ty::Map(k1, v1), Ty::Map(k2, v2)) => {
                meter.grow(&mut pending, &mut pending_capacity, 2)?;
                pending.push(((sa, v1), (sb, v2)));
                pending.push(((sa, k1), (sb, k2)));
            }
            (Ty::Tuple(x), Ty::Tuple(y)) if x.len() == y.len() => {
                meter.grow(&mut pending, &mut pending_capacity, x.len())?;
                pending.extend(
                    x.iter()
                        .zip(y)
                        .rev()
                        .map(|(left, right)| ((sa, left), (sb, right))),
                );
            }
            (Ty::Fn(p1, r1, row1), Ty::Fn(p2, r2, row2))
                if p1.len() == p2.len() && row1 == row2 =>
            {
                let additional = meter.add(p1.len(), 1)?;
                meter.grow(&mut pending, &mut pending_capacity, additional)?;
                pending.push(((sa, r1), (sb, r2)));
                pending.extend(
                    p1.iter()
                        .zip(p2)
                        .rev()
                        .map(|(left, right)| ((sa, left), (sb, right))),
                );
            }
            (Ty::Struct(i, x), Ty::Struct(j, y)) if i == j && x.len() == y.len() => {
                meter.grow(&mut pending, &mut pending_capacity, x.len())?;
                pending.extend(
                    x.iter()
                        .zip(y)
                        .rev()
                        .map(|(left, right)| ((sa, left), (sb, right))),
                );
            }
            (Ty::Enum(i, x), Ty::Enum(j, y)) if i == j && x.len() == y.len() => {
                meter.grow(&mut pending, &mut pending_capacity, x.len())?;
                pending.extend(
                    x.iter()
                        .zip(y)
                        .rev()
                        .map(|(left, right)| ((sa, left), (sb, right))),
                );
            }
            _ if a == b => {}
            _ => {
                meter.poll()?;
                return Ok(false);
            }
        }
    }
    meter.poll()?;
    Ok(true)
}

fn settle<'scoped, M: Producer>(
    meter: &M,
    mut here: Scoped<'scoped>,
    bound: &Bindings<'scoped>,
) -> Result<Scoped<'scoped>, M::Error> {
    while let Ty::Param(index) = here.1 {
        meter.work(1)?;
        match bound.get(&(here.0, *index)) {
            Some(next) => here = *next,
            None => break,
        }
    }
    Ok(here)
}

fn occurs<M: Producer>(
    meter: &M,
    key: (bool, u32),
    ty: Scoped<'_>,
    bound: &Bindings<'_>,
) -> Result<bool, M::Error> {
    meter.nodes(2)?;
    meter.prepay_retirement(2)?;
    let mut pending = Vec::new();
    let mut pending_capacity = 0;
    let mut seen = HashSet::new();
    let mut seen_capacity = 0;
    meter.grow(&mut pending, &mut pending_capacity, 1)?;
    pending.push(ty);
    while !pending.is_empty() {
        meter.work(1)?;
        meter.poll()?;
        let (side, ty) = pending.pop().expect("a pending overlap type");
        if let Ty::Param(index) = ty {
            let variable = (side, *index);
            if variable == key {
                meter.poll()?;
                return Ok(true);
            }
            meter.work(2)?;
            let fresh = !seen.contains(&variable);
            if fresh {
                meter.grow_set(&mut seen, &mut seen_capacity, 1)?;
                seen.insert(variable);
            }
            if fresh && let Some(value) = bound.get(&variable) {
                meter.grow(&mut pending, &mut pending_capacity, 1)?;
                pending.push(*value);
            }
        } else {
            for child in ty.children().rev() {
                meter.work(1)?;
                meter.grow(&mut pending, &mut pending_capacity, 1)?;
                pending.push((side, child));
            }
        }
    }
    meter.poll()?;
    Ok(false)
}
