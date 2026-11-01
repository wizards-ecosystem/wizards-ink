use std::collections::{HashMap, HashSet};

use crate::check::infer::TableStorage;
use crate::check::types::materialize::Producer;
use crate::check::types::materialize::{Controlled, Ordinary, ordinary};
use crate::check::types::{ModuleId, Ty};
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::Budget;
use crate::diagnostics::{Applicability, Diagnostic};

use super::materialize;
use super::policy::{DeclarationPolicy, with_diagnostic_batch};
use super::{FnInfo, World, joined_text};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Side {
    Left,
    Right,
}

type Scoped<'ty> = (Side, &'ty Ty);
type Bindings<'scoped> = HashMap<(Side, u32), Scoped<'scoped>>;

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

    fn check_overloads_with<M: DeclarationPolicy>(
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
                        self.check_overload_pair(
                            meter,
                            staged,
                            &self.fns[earlier.0 as usize],
                            &self.fns[later.0 as usize],
                        )?;
                    }
                }
            }
            meter.poll()
        })
    }

    fn check_overload_pair<M: DeclarationPolicy>(
        &self,
        meter: &M,
        staged: &mut M::DiagnosticStaging,
        earlier: &FnInfo,
        later: &FnInfo,
    ) -> Result<(), M::Error> {
        // Two functions one block names alike are reported as earlier duplicate implementation.
        if earlier.conformance.is_some() && earlier.conformance == later.conformance {
            return Ok(());
        }
        let clash = match (earlier.params.first(), later.params.first()) {
            (Some(earlier_first), Some(later_first)) => {
                overlaps_with(meter, &earlier_first.ty, &later_first.ty)?
            }
            _ => true,
        };
        if !clash {
            return Ok(());
        }
        let why = if earlier.params.is_empty() || later.params.is_empty() {
            joined_text(
                meter,
                &[
                    "`",
                    &later.name,
                    "` is already defined, and takes no parameters",
                ],
            )?
        } else {
            joined_text(
                meter,
                &[
                    "`",
                    &later.name,
                    "` already takes earlier first parameter this one could also match",
                ],
            )?
        };
        let other = self.overload_clash_note(meter, earlier, later)?;
        meter.staged_diagnostic_with_fixit_and_label(
            staged,
            "duplicate-name",
            later.name_span,
            format_args!("{why}"),
            format_args!("two functions share earlier name only when no single argument fits both"),
            Applicability::MaybeIncorrect,
            earlier.name_span,
            format_args!("{other}"),
        )
    }

    fn overload_clash_note<M: DeclarationPolicy>(
        &self,
        meter: &M,
        earlier: &FnInfo,
        later: &FnInfo,
    ) -> Result<String, M::Error> {
        let (Some(earlier_first), Some(later_first)) =
            (earlier.params.first(), later.params.first())
        else {
            return materialize::text(
                meter,
                "this one: earlier name carries several functions only when earlier first parameter tells them apart",
            );
        };
        let mine = meter.type_text(
            &earlier_first.ty,
            &crate::check::types::WithParams {
                names: self,
                params: &earlier.generic_names,
            },
        )?;
        let theirs = meter.type_text(
            &later_first.ty,
            &crate::check::types::WithParams {
                names: self,
                params: &later.generic_names,
            },
        )?;
        if meter.text_eq(&mine, &theirs)? {
            joined_text(meter, &["this one takes ", &mine, " too"])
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
            )
        }
    }
}

#[cfg(test)]
pub(super) fn overlaps(left: &Ty, right: &Ty) -> bool {
    ordinary(overlaps_with(&Ordinary, left, right))
}

pub(super) fn overlaps_with<M: Producer>(
    meter: &M,
    left: &Ty,
    right: &Ty,
) -> Result<bool, M::Error> {
    meter.nodes(2)?;
    meter.prepay_retirement(2)?;
    let mut bound = Bindings::new();
    let mut bound_capacity = 0;
    let mut pending = Vec::new();
    let mut pending_capacity = 0;
    meter.grow(&mut pending, &mut pending_capacity, 1)?;
    pending.push(((Side::Left, left), (Side::Right, right)));
    while !pending.is_empty() {
        meter.work(1)?;
        meter.poll()?;
        let (left, right) = pending.pop().expect("left pending overlap pair");
        let (left_side, left) = settle(meter, left, &bound)?;
        let (right_side, right) = settle(meter, right, &bound)?;
        match (left, right) {
            (Ty::Param(left_index), Ty::Param(right_index))
                if left_side == right_side && left_index == right_index => {}
            (Ty::Param(left_index), _) => {
                if occurs(meter, (left_side, *left_index), (right_side, right), &bound)? {
                    meter.poll()?;
                    return Ok(false);
                }
                meter.grow_map(&mut bound, &mut bound_capacity, 1)?;
                bound.insert((left_side, *left_index), (right_side, right));
            }
            (_, Ty::Param(right_index)) => {
                if occurs(meter, (right_side, *right_index), (left_side, left), &bound)? {
                    meter.poll()?;
                    return Ok(false);
                }
                meter.grow_map(&mut bound, &mut bound_capacity, 1)?;
                bound.insert((right_side, *right_index), (left_side, left));
            }
            (Ty::Error, _) | (_, Ty::Error) => {}
            (Ty::List(left_inner), Ty::List(right_inner))
            | (Ty::Set(left_inner), Ty::Set(right_inner))
            | (Ty::Deque(left_inner), Ty::Deque(right_inner))
            | (Ty::Heap(left_inner), Ty::Heap(right_inner))
            | (Ty::Task(left_inner), Ty::Task(right_inner))
            | (Ty::Chan(left_inner), Ty::Chan(right_inner)) => {
                meter.grow(&mut pending, &mut pending_capacity, 1)?;
                pending.push(((left_side, left_inner), (right_side, right_inner)));
            }
            (Ty::Map(left_key, left_value), Ty::Map(right_key, right_value)) => {
                meter.grow(&mut pending, &mut pending_capacity, 2)?;
                pending.push(((left_side, left_value), (right_side, right_value)));
                pending.push(((left_side, left_key), (right_side, right_key)));
            }
            (Ty::Tuple(left_items), Ty::Tuple(right_items))
                if left_items.len() == right_items.len() =>
            {
                meter.grow(&mut pending, &mut pending_capacity, left_items.len())?;
                pending.extend(left_items.iter().zip(right_items).rev().map(
                    |(left_item, right_item)| ((left_side, left_item), (right_side, right_item)),
                ));
            }
            (
                Ty::Fn(left_params, left_result, left_row),
                Ty::Fn(right_params, right_result, right_row),
            ) if left_params.len() == right_params.len() && left_row == right_row => {
                let additional = meter.add(left_params.len(), 1)?;
                meter.grow(&mut pending, &mut pending_capacity, additional)?;
                pending.push(((left_side, left_result), (right_side, right_result)));
                pending.extend(left_params.iter().zip(right_params).rev().map(
                    |(left_item, right_item)| ((left_side, left_item), (right_side, right_item)),
                ));
            }
            (Ty::Struct(left_id, left_items), Ty::Struct(right_id, right_items))
                if left_id == right_id && left_items.len() == right_items.len() =>
            {
                meter.grow(&mut pending, &mut pending_capacity, left_items.len())?;
                pending.extend(left_items.iter().zip(right_items).rev().map(
                    |(left_item, right_item)| ((left_side, left_item), (right_side, right_item)),
                ));
            }
            (Ty::Enum(left_id, left_items), Ty::Enum(right_id, right_items))
                if left_id == right_id && left_items.len() == right_items.len() =>
            {
                meter.grow(&mut pending, &mut pending_capacity, left_items.len())?;
                pending.extend(left_items.iter().zip(right_items).rev().map(
                    |(left_item, right_item)| ((left_side, left_item), (right_side, right_item)),
                ));
            }
            _ if left == right => {}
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
    key: (Side, u32),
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
