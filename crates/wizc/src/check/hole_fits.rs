use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::{
    Budget, COLLECTION_ELEMENT_RETIREMENT_WORK, COLLECTION_SHELL_RETIREMENT_WORK,
    TEXT_RETIREMENT_WORK, append_owned_text, retire_admitted_collection, retire_collection,
};

use super::types::Ty;
use super::types::materialize::{Controlled, Materializer, Producer};

const CHOICE_RETIREMENT_WORK: u64 = 1;
const SHAPE_FRAME_RETIREMENT_WORK: usize = 1;
const HOLE_FITS_RETIREMENT_WORK: usize = 1;

trait ChoiceProducer: Producer {
    fn append_choice_text(
        &self,
        output: &mut String,
        capacity: &mut u64,
        text: &str,
    ) -> Result<(), Self::Error>;
}

impl ChoiceProducer for Controlled<'_> {
    fn append_choice_text(
        &self,
        output: &mut String,
        capacity: &mut u64,
        text: &str,
    ) -> Result<(), Self::Error> {
        append_owned_text(self.0, output, capacity, text)
    }
}

#[cfg(test)]
impl ChoiceProducer for super::types::materialize::Ordinary {
    fn append_choice_text(
        &self,
        output: &mut String,
        capacity: &mut u64,
        text: &str,
    ) -> Result<(), Self::Error> {
        self.append(output, capacity, text)
    }
}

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

    fn append<M: ChoiceProducer>(&mut self, meter: &M, text: &str) -> Result<(), M::Error> {
        meter.append_choice_text(&mut self.value, &mut self.capacity, text)
    }

    fn into_inner(self) -> String {
        self.value
    }
}

#[must_use]
struct PrepaidChoice(Choice);

impl PrepaidChoice {
    fn exact<M: ChoiceProducer>(meter: &M, candidate: usize, name: &str) -> Result<Self, M::Error> {
        let mut text = ChoiceText::new();
        text.append(meter, name)?;
        meter.nodes(1)?;
        meter.prepay_retirement(materializer_work(CHOICE_RETIREMENT_WORK))?;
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

    fn refine<M: ChoiceProducer>(
        meter: &M,
        candidate: usize,
        name: &str,
        arguments: usize,
    ) -> Result<Self, M::Error> {
        let mut text = ChoiceText::new();
        text.append(meter, name)?;
        text.append(meter, "(")?;
        for index in 0..arguments {
            meter.work(1)?;
            if index != 0 {
                text.append(meter, ", ")?;
            }
            text.append(meter, "_")?;
        }
        text.append(meter, ")")?;
        meter.nodes(1)?;
        meter.prepay_retirement(materializer_work(CHOICE_RETIREMENT_WORK))?;
        Ok(Self(Choice {
            candidate,
            text: text.into_inner(),
            kind: Kind::Refine,
        }))
    }

    fn retire<M: Materializer>(self, meter: &M) -> Result<(), M::Error> {
        let retirement = (|| {
            meter.work(materializer_work(CHOICE_RETIREMENT_WORK))?;
            meter.work(text_retirement_work(&self.0.text))?;
            meter.poll()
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
    fn new_for<M: Producer>(meter: &M) -> Result<Self, M::Error> {
        meter.prepay_retirement(materializer_work(COLLECTION_SHELL_RETIREMENT_WORK))?;
        Ok(Self {
            values: Vec::new(),
            capacity: 0,
        })
    }

    fn push<M: Producer>(&mut self, meter: &M, value: PrepaidChoice) -> Result<(), M::Error> {
        meter.prepay_retirement(materializer_work(COLLECTION_ELEMENT_RETIREMENT_WORK))?;
        meter.grow(&mut self.values, &mut self.capacity, 1)?;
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
    fn new_for<M: Producer>(meter: &M) -> Result<Self, M::Error> {
        meter.prepay_retirement(materializer_work(COLLECTION_SHELL_RETIREMENT_WORK))?;
        Ok(Self {
            values: Vec::new(),
            capacity: 0,
        })
    }

    fn push<M: Producer>(
        &mut self,
        meter: &M,
        rank: (usize, usize),
        choice: PrepaidChoice,
    ) -> Result<(), M::Error> {
        meter.prepay_retirement(materializer_work(COLLECTION_ELEMENT_RETIREMENT_WORK))?;
        meter.grow(&mut self.values, &mut self.capacity, 1)?;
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
    fn new_for<M: Producer>(meter: &M) -> Result<Self, M::Error> {
        meter.prepay_retirement(materializer_work(COLLECTION_SHELL_RETIREMENT_WORK))?;
        Ok(Self {
            values: Vec::new(),
            capacity: 0,
        })
    }

    fn push<M: Producer>(&mut self, meter: &M, value: PrepaidChoice) -> Result<(), M::Error> {
        meter.prepay_retirement(materializer_work(COLLECTION_ELEMENT_RETIREMENT_WORK))?;
        meter.grow(&mut self.values, &mut self.capacity, 1)?;
        self.values.push(value.into_inner());
        meter.poll()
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
    #[cfg(test)]
    pub(crate) fn new(
        expected: &'expected Ty,
        allowed: &'expected [String],
        enclosing: Option<&'expected str>,
    ) -> Self {
        super::types::materialize::ordinary(Self::new_for(
            &super::types::materialize::Ordinary,
            expected,
            allowed,
            enclosing,
        ))
    }

    pub(crate) fn new_in(
        budget: &dyn Budget,
        expected: &'expected Ty,
        allowed: &'expected [String],
        enclosing: Option<&'expected str>,
    ) -> Result<Self, CompilerError> {
        Self::new_for(&Controlled(budget), expected, allowed, enclosing)
    }

    #[cfg(test)]
    pub(crate) fn accepts(&self, name: &str, effects: &[String]) -> bool {
        super::types::materialize::ordinary(self.accepts_for(
            &super::types::materialize::Ordinary,
            name,
            effects,
        ))
    }

    pub(crate) fn accepts_in(
        &self,
        budget: &dyn Budget,
        name: &str,
        effects: &[String],
    ) -> Result<bool, CompilerError> {
        self.accepts_for(&Controlled(budget), name, effects)
    }

    #[cfg(test)]
    pub(crate) fn consider(&mut self, candidate: Candidate<'_>) {
        super::types::materialize::ordinary(
            self.consider_for(&super::types::materialize::Ordinary, candidate),
        )
    }

    pub(crate) fn consider_in(
        &mut self,
        budget: &dyn Budget,
        candidate: Candidate<'_>,
    ) -> Result<(), CompilerError> {
        self.consider_for(&Controlled(budget), candidate)
    }

    #[cfg(test)]
    pub(crate) fn finish(self) -> Vec<Choice> {
        super::types::materialize::ordinary(self.finish_for(&super::types::materialize::Ordinary))
    }

    pub(crate) fn finish_in(self, budget: &dyn Budget) -> Result<Vec<Choice>, CompilerError> {
        self.finish_for(&Controlled(budget))
    }

    fn new_for<M: Producer>(
        meter: &M,
        expected: &'expected Ty,
        allowed: &'expected [String],
        enclosing: Option<&'expected str>,
    ) -> Result<Self, M::Error> {
        let exact = ExactChoices::new_for(meter)?;
        let refine = RefinedChoices::new_for(meter)?;
        meter.prepay_retirement(HOLE_FITS_RETIREMENT_WORK)?;
        Ok(Self {
            expected,
            allowed,
            enclosing,
            exact,
            refine,
        })
    }

    fn accepts_for<M: Materializer>(
        &self,
        meter: &M,
        name: &str,
        effects: &[String],
    ) -> Result<bool, M::Error> {
        meter.work(1)?;
        if let Some(enclosing) = self.enclosing
            && meter.text_eq(enclosing, name)?
        {
            return Ok(false);
        }
        for effect in effects {
            meter.work(1)?;
            let mut found = false;
            for allowed in self.allowed {
                meter.work(1)?;
                if meter.text_eq(effect, allowed)? {
                    found = true;
                    break;
                }
            }
            if !found {
                return Ok(false);
            }
        }
        meter.poll()?;
        Ok(true)
    }

    fn consider_for<M: ChoiceProducer>(
        &mut self,
        meter: &M,
        candidate: Candidate<'_>,
    ) -> Result<(), M::Error> {
        if !self.accepts_for(meter, candidate.name, candidate.effects)? {
            return Ok(());
        }
        if shape_matches_for(meter, &candidate.ty, self.expected)? {
            let choice = PrepaidChoice::exact(meter, candidate.index, candidate.name)?;
            self.exact.push(meter, choice)?;
            meter.poll()?;
            return Ok(());
        }
        if let Ty::Fn(params, return_type, _) = &candidate.ty
            && params.len() <= 2
            && shape_matches_for(meter, return_type, self.expected)?
        {
            let choice =
                PrepaidChoice::refine(meter, candidate.index, candidate.name, params.len())?;
            self.refine
                .push(meter, (params.len(), candidate.effects.len()), choice)?;
        }
        meter.poll()?;
        Ok(())
    }

    fn finish_for<M: Producer>(mut self, meter: &M) -> Result<Vec<Choice>, M::Error> {
        let mut exact_bytes = 0;
        for choice in &self.exact.values {
            meter.work(1)?;
            exact_bytes = meter.add(exact_bytes, choice.text().len())?;
        }
        meter.sort(self.exact.values.len(), exact_bytes)?;
        self.exact.values.sort_by(|a, b| a.text().cmp(b.text()));
        let mut refine_bytes = 0;
        for value in &self.refine.values {
            meter.work(1)?;
            refine_bytes = meter.add(refine_bytes, value.choice.text().len())?;
        }
        meter.sort(self.refine.values.len(), refine_bytes)?;
        self.refine
            .values
            .sort_by(|a, b| (a.rank, a.choice.text()).cmp(&(b.rank, b.choice.text())));
        let choice_count = meter.add(self.exact.values.len(), self.refine.values.len())?;
        let mut output = ReturnedChoices::new_for(meter)?;
        meter.poll()?;
        meter.work(HOLE_FITS_RETIREMENT_WORK)?;
        let Self { exact, refine, .. } = self;
        let returned = choice_count.min(20);
        let mut visited = 0;
        let mut transfer = |meter: &M, choice: PrepaidChoice| {
            if visited < returned {
                output.push(meter, choice)?;
            } else {
                choice.retire(meter)?;
            }
            visited += 1;
            Ok(())
        };
        retire_materialized_collection(meter, exact.into_values(), &mut transfer)?;
        retire_materialized_collection(meter, refine.into_values(), &mut transfer)?;
        Ok(output.into_inner())
    }
}

#[must_use]
struct ShapeFrames<'values> {
    values: Vec<(&'values Ty, &'values Ty)>,
    capacity: u64,
}

impl<'values> ShapeFrames<'values> {
    fn new_for<M: Producer>(meter: &M) -> Result<Self, M::Error> {
        meter.prepay_retirement(materializer_work(COLLECTION_SHELL_RETIREMENT_WORK))?;
        Ok(Self {
            values: Vec::new(),
            capacity: 0,
        })
    }

    fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    fn push<M: Producer>(
        &mut self,
        meter: &M,
        candidate: &'values Ty,
        expected: &'values Ty,
    ) -> Result<(), M::Error> {
        meter.prepay_retirement(materializer_work(COLLECTION_ELEMENT_RETIREMENT_WORK))?;
        meter.prepay_retirement(SHAPE_FRAME_RETIREMENT_WORK)?;
        meter.nodes(1)?;
        meter.grow(&mut self.values, &mut self.capacity, 1)?;
        self.values.push((candidate, expected));
        Ok(())
    }

    fn pop<M: Materializer>(
        &mut self,
        meter: &M,
    ) -> Result<Option<(&'values Ty, &'values Ty)>, M::Error> {
        if self.values.is_empty() {
            return Ok(None);
        }
        meter.work(1)?;
        meter.work(SHAPE_FRAME_RETIREMENT_WORK)?;
        meter.poll()?;
        Ok(self.values.pop())
    }

    fn finish_bool<M: Materializer>(
        self,
        meter: &M,
        result: Result<bool, M::Error>,
    ) -> Result<bool, M::Error> {
        meter.poll()?;
        let Self { values, .. } = self;
        retire_materialized_collection(meter, values.into_iter(), |meter, _| {
            meter.work(SHAPE_FRAME_RETIREMENT_WORK)
        })?;
        result
    }
}

pub(crate) fn prepare_choice_text_transfer(
    budget: &dyn Budget,
    choices: Vec<Choice>,
) -> Result<std::vec::IntoIter<Choice>, CompilerError> {
    let retirement = charge_choice_collection_retirement_walk(budget, &choices, |_, _| Ok(()));
    match retirement {
        Ok(()) => Ok(choices.into_iter()),
        Err(error) => {
            drop(choices);
            Err(error)
        }
    }
}

#[cfg(test)]
pub(crate) fn retire_choice_collection(
    budget: &dyn Budget,
    choices: Vec<Choice>,
) -> Result<(), CompilerError> {
    let retirement =
        charge_choice_collection_retirement_walk(budget, &choices, |budget, choice| {
            crate::compiler_control::materialize::retire_text(budget, &choice.text)
        });
    drop(choices);
    retirement
}

fn materializer_work(work: u64) -> usize {
    usize::try_from(work).expect("shared retirement work fits the materializer count")
}

fn text_retirement_work(text: &str) -> usize {
    materializer_work(u64::from(!text.is_empty()) * TEXT_RETIREMENT_WORK)
}

fn shape_matches_for<'candidate, M: Producer>(
    meter: &M,
    candidate: &'candidate Ty,
    expected: &'candidate Ty,
) -> Result<bool, M::Error> {
    let mut pending = ShapeFrames::new_for(meter)?;
    let result = (|| {
        pending.push(meter, candidate, expected)?;
        while !pending.is_empty() {
            let (candidate, expected) = pending.pop(meter)?.expect("a pending shape frame");
            match (candidate, expected) {
                (Ty::Param(_), _) | (_, Ty::Param(_)) | (Ty::Error, _) | (_, Ty::Error) => {}
                (Ty::List(a), Ty::List(b))
                | (Ty::Set(a), Ty::Set(b))
                | (Ty::Deque(a), Ty::Deque(b))
                | (Ty::Heap(a), Ty::Heap(b))
                | (Ty::Task(a), Ty::Task(b))
                | (Ty::Chan(a), Ty::Chan(b)) => {
                    pending.push(meter, a, b)?;
                }
                (
                    Ty::Map(candidate_key, candidate_value),
                    Ty::Map(expected_key, expected_value),
                ) => {
                    pending.push(meter, candidate_value, expected_value)?;
                    pending.push(meter, candidate_key, expected_key)?;
                }
                (Ty::Tuple(a), Ty::Tuple(b)) if a.len() == b.len() => {
                    for (candidate, expected) in a.iter().zip(b).rev() {
                        meter.work(1)?;
                        pending.push(meter, candidate, expected)?;
                    }
                }
                (
                    Ty::Fn(candidates, candidate_result, _),
                    Ty::Fn(expecteds, expected_result, _),
                ) if candidates.len() == expecteds.len() => {
                    pending.push(meter, candidate_result, expected_result)?;
                    for (candidate, expected) in candidates.iter().zip(expecteds).rev() {
                        meter.work(1)?;
                        pending.push(meter, candidate, expected)?;
                    }
                }
                (Ty::Struct(left, candidates), Ty::Struct(right, expecteds))
                    if left == right && candidates.len() == expecteds.len() =>
                {
                    for (candidate, expected) in candidates.iter().zip(expecteds).rev() {
                        meter.work(1)?;
                        pending.push(meter, candidate, expected)?;
                    }
                }
                (Ty::Enum(left, candidates), Ty::Enum(right, expecteds))
                    if left == right && candidates.len() == expecteds.len() =>
                {
                    for (candidate, expected) in candidates.iter().zip(expecteds).rev() {
                        meter.work(1)?;
                        pending.push(meter, candidate, expected)?;
                    }
                }
                (Ty::Fixed(candidate), Ty::Fixed(expected)) if candidate == expected => {}
                (Ty::Raw(candidate), Ty::Raw(expected)) if candidate == expected => {}
                (Ty::Int, Ty::Int)
                | (Ty::Float, Ty::Float)
                | (Ty::Bool, Ty::Bool)
                | (Ty::Str, Ty::Str)
                | (Ty::Bytes, Ty::Bytes)
                | (Ty::Never, Ty::Never) => {}
                (Ty::Var(candidate), Ty::Var(expected)) if candidate == expected => {}
                _ => return Ok(false),
            }
        }
        meter.poll()?;
        Ok(true)
    })();
    pending.finish_bool(meter, result)
}

fn retire_materialized_collection<M, I>(
    meter: &M,
    values: I,
    mut retire: impl FnMut(&M, I::Item) -> Result<(), M::Error>,
) -> Result<(), M::Error>
where
    M: Materializer,
    I: ExactSizeIterator,
{
    retire_admitted_collection(
        values,
        |work| meter.work(materializer_work(work)),
        |value| retire(meter, value),
        || meter.poll(),
    )
}

fn charge_choice_collection_retirement_walk(
    budget: &dyn Budget,
    choices: &[Choice],
    mut finish_text: impl FnMut(&dyn Budget, &Choice) -> Result<(), CompilerError>,
) -> Result<(), CompilerError> {
    retire_collection(budget, choices.iter(), true, |budget, choice| {
        budget.work(CHOICE_RETIREMENT_WORK)?;
        finish_text(budget, choice)
    })
}

#[cfg(test)]
fn shape_matches(candidate: &Ty, expected: &Ty) -> bool {
    super::types::materialize::ordinary(shape_matches_for(
        &super::types::materialize::Ordinary,
        candidate,
        expected,
    ))
}

#[cfg(test)]
mod tests;
