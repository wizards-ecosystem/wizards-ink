use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{
    COLLECTION_ELEMENT_RETIREMENT_WORK, COLLECTION_SHELL_RETIREMENT_WORK, TEXT_RETIREMENT_WORK,
    append_prepaid_text, reserve_next, retire_collection, text_eq,
};

use super::types::Ty;

const CHOICE_RETIREMENT_WORK: u64 = 1;
const SHAPE_FRAME_RETIREMENT_WORK: u64 = 1;
const HOLE_FITS_RETIREMENT_WORK: u64 = 1;
const MAX_RETURNED_CHOICES: usize = 20;

pub(crate) struct Candidate<'name> {
    pub index: usize,
    pub name: &'name str,
    pub ty: Ty,
    pub effects: &'name [String],
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Kind {
    Exact,
    Refine,
}

#[derive(PartialEq, Eq, Debug)]
pub(crate) struct Choice {
    pub candidate: usize,
    pub text: String,
    pub kind: Kind,
}

#[must_use]
struct ChoiceText {
    value: String,
    capacity: u64,
}

impl ChoiceText {
    fn new() -> Self {
        Self {
            value: String::new(),
            capacity: 0,
        }
    }

    fn append(&mut self, budget: &dyn Budget, text: &str) -> Result<(), CompilerError> {
        append_prepaid_text(budget, &mut self.value, &mut self.capacity, text)
    }

    fn into_inner(self) -> String {
        self.value
    }
}

#[must_use]
struct PrepaidChoice(Choice);

impl PrepaidChoice {
    fn exact(budget: &dyn Budget, candidate: usize, name: &str) -> Result<Self, CompilerError> {
        let mut text = ChoiceText::new();
        text.append(budget, name)?;
        budget.nodes(1)?;
        prepay_retirement(budget, CHOICE_RETIREMENT_WORK)?;
        Ok(Self(Choice {
            candidate,
            text: text.into_inner(),
            kind: Kind::Exact,
        }))
    }

    fn text(&self) -> &str {
        &self.0.text
    }

    fn into_inner(self) -> Choice {
        self.0
    }

    fn refine(
        budget: &dyn Budget,
        candidate: usize,
        name: &str,
        arguments: usize,
    ) -> Result<Self, CompilerError> {
        let mut text = ChoiceText::new();
        text.append(budget, name)?;
        text.append(budget, "(")?;
        for index in 0..arguments {
            budget.work(1)?;
            if index != 0 {
                text.append(budget, ", ")?;
            }
            text.append(budget, "_")?;
        }
        text.append(budget, ")")?;
        budget.nodes(1)?;
        prepay_retirement(budget, CHOICE_RETIREMENT_WORK)?;
        Ok(Self(Choice {
            candidate,
            text: text.into_inner(),
            kind: Kind::Refine,
        }))
    }

    fn retire(self, budget: &dyn Budget) -> Result<(), CompilerError> {
        let retirement = (|| {
            budget.work(CHOICE_RETIREMENT_WORK)?;
            budget.work(text_retirement_work(&self.0.text))?;
            budget.poll()
        })();
        drop(self);
        retirement
    }
}

#[must_use]
struct ExactChoices {
    values: Vec<PrepaidChoice>,
    capacity: u64,
}

impl ExactChoices {
    fn new(budget: &dyn Budget) -> Result<Self, CompilerError> {
        prepay_retirement(budget, COLLECTION_SHELL_RETIREMENT_WORK)?;
        Ok(Self {
            values: Vec::new(),
            capacity: 0,
        })
    }

    fn push(&mut self, budget: &dyn Budget, value: PrepaidChoice) -> Result<(), CompilerError> {
        prepay_retirement(budget, COLLECTION_ELEMENT_RETIREMENT_WORK)?;
        reserve_next(budget, &mut self.values, &mut self.capacity)?;
        self.values.push(value);
        Ok(())
    }

    fn into_values(self) -> std::vec::IntoIter<PrepaidChoice> {
        self.values.into_iter()
    }
}

struct RefinedChoice {
    rank: (usize, usize),
    choice: PrepaidChoice,
}

#[must_use]
struct RefinedChoices {
    values: Vec<RefinedChoice>,
    capacity: u64,
}

impl RefinedChoices {
    fn new(budget: &dyn Budget) -> Result<Self, CompilerError> {
        prepay_retirement(budget, COLLECTION_SHELL_RETIREMENT_WORK)?;
        Ok(Self {
            values: Vec::new(),
            capacity: 0,
        })
    }

    fn push(
        &mut self,
        budget: &dyn Budget,
        rank: (usize, usize),
        choice: PrepaidChoice,
    ) -> Result<(), CompilerError> {
        prepay_retirement(budget, COLLECTION_ELEMENT_RETIREMENT_WORK)?;
        reserve_next(budget, &mut self.values, &mut self.capacity)?;
        self.values.push(RefinedChoice { rank, choice });
        Ok(())
    }

    fn into_values(self) -> impl ExactSizeIterator<Item = PrepaidChoice> {
        self.values.into_iter().map(|value| value.choice)
    }
}

#[must_use]
struct ReturnedChoices {
    values: Vec<Choice>,
    capacity: u64,
}

impl ReturnedChoices {
    fn new(budget: &dyn Budget) -> Result<Self, CompilerError> {
        prepay_retirement(budget, COLLECTION_SHELL_RETIREMENT_WORK)?;
        Ok(Self {
            values: Vec::new(),
            capacity: 0,
        })
    }

    fn push(&mut self, budget: &dyn Budget, value: PrepaidChoice) -> Result<(), CompilerError> {
        prepay_retirement(budget, COLLECTION_ELEMENT_RETIREMENT_WORK)?;
        reserve_next(budget, &mut self.values, &mut self.capacity)?;
        self.values.push(value.into_inner());
        budget.poll()
    }

    fn into_inner(self) -> Vec<Choice> {
        self.values
    }
}

pub(crate) struct HoleFits<'expected> {
    expected: &'expected Ty,
    allowed: &'expected [String],
    enclosing: Option<&'expected str>,
    exact: ExactChoices,
    refine: RefinedChoices,
}

impl<'expected> HoleFits<'expected> {
    pub(crate) fn new_in(
        budget: &dyn Budget,
        expected: &'expected Ty,
        allowed: &'expected [String],
        enclosing: Option<&'expected str>,
    ) -> Result<Self, CompilerError> {
        let exact = ExactChoices::new(budget)?;
        let refine = RefinedChoices::new(budget)?;
        prepay_retirement(budget, HOLE_FITS_RETIREMENT_WORK)?;
        Ok(Self {
            expected,
            allowed,
            enclosing,
            exact,
            refine,
        })
    }

    pub(crate) fn accepts_in(
        &self,
        budget: &dyn Budget,
        name: &str,
        effects: &[String],
    ) -> Result<bool, CompilerError> {
        budget.work(1)?;
        if let Some(enclosing) = self.enclosing
            && text_eq(budget, enclosing, name)?
        {
            return Ok(false);
        }
        for effect in effects {
            budget.work(1)?;
            let mut found = false;
            for allowed in self.allowed {
                budget.work(1)?;
                if text_eq(budget, effect, allowed)? {
                    found = true;
                    break;
                }
            }
            if !found {
                return Ok(false);
            }
        }
        budget.poll()?;
        Ok(true)
    }

    pub(crate) fn consider_in(
        &mut self,
        budget: &dyn Budget,
        candidate: &Candidate<'_>,
    ) -> Result<(), CompilerError> {
        if !self.accepts_in(budget, candidate.name, candidate.effects)? {
            return Ok(());
        }
        if shape_matches(budget, &candidate.ty, self.expected)? {
            let choice = PrepaidChoice::exact(budget, candidate.index, candidate.name)?;
            self.exact.push(budget, choice)?;
            budget.poll()?;
            return Ok(());
        }
        if let Ty::Fn(params, return_type, _) = &candidate.ty
            && params.len() <= 2
            && shape_matches(budget, return_type, self.expected)?
        {
            let choice =
                PrepaidChoice::refine(budget, candidate.index, candidate.name, params.len())?;
            self.refine
                .push(budget, (params.len(), candidate.effects.len()), choice)?;
        }
        budget.poll()?;
        Ok(())
    }

    pub(crate) fn finish_in(mut self, budget: &dyn Budget) -> Result<Vec<Choice>, CompilerError> {
        let mut exact_bytes = 0;
        for choice in &self.exact.values {
            budget.work(1)?;
            exact_bytes = add(budget, exact_bytes, choice.text().len())?;
        }
        sort(budget, self.exact.values.len(), exact_bytes)?;
        self.exact
            .values
            .sort_by(|left, right| left.text().cmp(right.text()));
        let mut refine_bytes = 0;
        for value in &self.refine.values {
            budget.work(1)?;
            refine_bytes = add(budget, refine_bytes, value.choice.text().len())?;
        }
        sort(budget, self.refine.values.len(), refine_bytes)?;
        self.refine.values.sort_by(|left, right| {
            (left.rank, left.choice.text()).cmp(&(right.rank, right.choice.text()))
        });
        let choice_count = add(budget, self.exact.values.len(), self.refine.values.len())?;
        let mut choices = ReturnedChoices::new(budget)?;
        budget.poll()?;
        budget.work(HOLE_FITS_RETIREMENT_WORK)?;
        let Self { exact, refine, .. } = self;
        let returned = choice_count.min(MAX_RETURNED_CHOICES);
        let mut visited = 0;
        let mut transfer = |budget: &dyn Budget, choice: PrepaidChoice| {
            if visited < returned {
                choices.push(budget, choice)?;
            } else {
                choice.retire(budget)?;
            }
            visited += 1;
            Ok(())
        };
        retire_collection(budget, exact.into_values(), true, &mut transfer)?;
        retire_collection(budget, refine.into_values(), true, &mut transfer)?;
        Ok(choices.into_inner())
    }
}

#[must_use]
struct ShapeFrames<'values> {
    values: Vec<(&'values Ty, &'values Ty)>,
    capacity: u64,
}

impl<'values> ShapeFrames<'values> {
    fn new(budget: &dyn Budget) -> Result<Self, CompilerError> {
        prepay_retirement(budget, COLLECTION_SHELL_RETIREMENT_WORK)?;
        Ok(Self {
            values: Vec::new(),
            capacity: 0,
        })
    }

    fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    fn push(
        &mut self,
        budget: &dyn Budget,
        candidate: &'values Ty,
        expected: &'values Ty,
    ) -> Result<(), CompilerError> {
        prepay_retirement(budget, COLLECTION_ELEMENT_RETIREMENT_WORK)?;
        prepay_retirement(budget, SHAPE_FRAME_RETIREMENT_WORK)?;
        budget.nodes(1)?;
        reserve_next(budget, &mut self.values, &mut self.capacity)?;
        self.values.push((candidate, expected));
        Ok(())
    }

    fn pop(
        &mut self,
        budget: &dyn Budget,
    ) -> Result<Option<(&'values Ty, &'values Ty)>, CompilerError> {
        if self.values.is_empty() {
            return Ok(None);
        }
        budget.work(1)?;
        budget.work(SHAPE_FRAME_RETIREMENT_WORK)?;
        budget.poll()?;
        Ok(self.values.pop())
    }

    fn finish_bool(
        self,
        budget: &dyn Budget,
        result: Result<bool, CompilerError>,
    ) -> Result<bool, CompilerError> {
        budget.poll()?;
        let Self { values, .. } = self;
        retire_collection(budget, values.into_iter(), true, |budget, _| {
            budget.work(SHAPE_FRAME_RETIREMENT_WORK)
        })?;
        result
    }
}

pub(crate) fn prepare_choice_text_transfer(
    budget: &dyn Budget,
    choices: Vec<Choice>,
) -> Result<std::vec::IntoIter<Choice>, CompilerError> {
    let retirement = retire_collection(budget, choices.iter(), true, |budget, _| {
        budget.work(CHOICE_RETIREMENT_WORK)
    });
    match retirement {
        Ok(()) => Ok(choices.into_iter()),
        Err(error) => {
            drop(choices);
            Err(error)
        }
    }
}

fn prepay_retirement(budget: &dyn Budget, work: u64) -> Result<(), CompilerError> {
    budget.admit_retirement(work)?;
    budget.poll()
}

fn text_retirement_work(text: &str) -> u64 {
    u64::from(!text.is_empty()) * TEXT_RETIREMENT_WORK
}

fn shape_matches<'candidate>(
    budget: &dyn Budget,
    candidate: &'candidate Ty,
    expected: &'candidate Ty,
) -> Result<bool, CompilerError> {
    let mut pending = ShapeFrames::new(budget)?;
    let result = (|| {
        pending.push(budget, candidate, expected)?;
        while !pending.is_empty() {
            let (candidate, expected) = pending.pop(budget)?.expect("a pending shape frame");
            match (candidate, expected) {
                (Ty::Param(_) | Ty::Error, _)
                | (_, Ty::Param(_) | Ty::Error)
                | (Ty::Int, Ty::Int)
                | (Ty::Float, Ty::Float)
                | (Ty::Bool, Ty::Bool)
                | (Ty::Str, Ty::Str)
                | (Ty::Bytes, Ty::Bytes)
                | (Ty::Never, Ty::Never) => {}
                (Ty::List(candidate), Ty::List(expected))
                | (Ty::Set(candidate), Ty::Set(expected))
                | (Ty::Deque(candidate), Ty::Deque(expected))
                | (Ty::Heap(candidate), Ty::Heap(expected))
                | (Ty::Task(candidate), Ty::Task(expected))
                | (Ty::Chan(candidate), Ty::Chan(expected)) => {
                    pending.push(budget, candidate, expected)?;
                }
                (
                    Ty::Map(candidate_key, candidate_value),
                    Ty::Map(expected_key, expected_value),
                ) => {
                    pending.push(budget, candidate_value, expected_value)?;
                    pending.push(budget, candidate_key, expected_key)?;
                }
                (Ty::Tuple(candidates), Ty::Tuple(expecteds))
                    if candidates.len() == expecteds.len() =>
                {
                    for (candidate, expected) in candidates.iter().zip(expecteds).rev() {
                        budget.work(1)?;
                        pending.push(budget, candidate, expected)?;
                    }
                }
                (
                    Ty::Fn(candidates, candidate_result, _),
                    Ty::Fn(expecteds, expected_result, _),
                ) if candidates.len() == expecteds.len() => {
                    pending.push(budget, candidate_result, expected_result)?;
                    for (candidate, expected) in candidates.iter().zip(expecteds).rev() {
                        budget.work(1)?;
                        pending.push(budget, candidate, expected)?;
                    }
                }
                (Ty::Struct(left, candidates), Ty::Struct(right, expecteds))
                    if left == right && candidates.len() == expecteds.len() =>
                {
                    for (candidate, expected) in candidates.iter().zip(expecteds).rev() {
                        budget.work(1)?;
                        pending.push(budget, candidate, expected)?;
                    }
                }
                (Ty::Enum(left, candidates), Ty::Enum(right, expecteds))
                    if left == right && candidates.len() == expecteds.len() =>
                {
                    for (candidate, expected) in candidates.iter().zip(expecteds).rev() {
                        budget.work(1)?;
                        pending.push(budget, candidate, expected)?;
                    }
                }
                (Ty::Fixed(candidate), Ty::Fixed(expected)) if candidate == expected => {}
                (Ty::Raw(candidate), Ty::Raw(expected)) if candidate == expected => {}
                (Ty::Var(candidate), Ty::Var(expected)) if candidate == expected => {}
                _ => return Ok(false),
            }
        }
        budget.poll()?;
        Ok(true)
    })();
    pending.finish_bool(budget, result)
}

fn add(budget: &dyn Budget, left: usize, right: usize) -> Result<usize, CompilerError> {
    left.checked_add(right)
        .ok_or_else(|| budget.overflow_error())
}

fn sort(budget: &dyn Budget, items: usize, key_bytes: usize) -> Result<(), CompilerError> {
    let items = u64::try_from(items).map_err(|_| budget.overflow_error())?;
    let key_bytes = u64::try_from(key_bytes).map_err(|_| budget.overflow_error())?;
    budget.sort(items, key_bytes)
}

#[cfg(test)]
fn retire_choice_collection(
    budget: &dyn Budget,
    choices: Vec<Choice>,
) -> Result<(), CompilerError> {
    let retirement = retire_collection(budget, choices.iter(), true, |budget, choice| {
        budget.work(CHOICE_RETIREMENT_WORK)?;
        crate::compiler_control::materialize::retire_text(budget, &choice.text)
    });
    drop(choices);
    retirement
}

#[cfg(test)]
mod tests;
