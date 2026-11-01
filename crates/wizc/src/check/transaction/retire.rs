use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::hash::Hash;
use std::marker::PhantomData;
use std::sync::Weak;

use crate::ast::{ExprId, PatId};
use crate::check::traits::{Trait, TraitSet};
use crate::check::types::{
    BuiltinId, ConformanceId, ConstId, EnumId, FnId, InterfaceId, ModuleId, StructId, Ty,
};
use crate::compiler_control::materialize::{
    Budget, Prepaid, RetirementPermit, format_text, reserve_vec,
};
use crate::compiler_control::{
    CompilerError, CompilerUsage, LOGICAL_NODE_BYTES, LOGICAL_SLOT_BYTES,
};
use crate::diagnostics::{Applicability, Diagnostic, FixIt, Label, Severity, TextEdit};
use crate::span::Span;

use super::Append;

macro_rules! scalars {
    ($($ty:ty),* $(,)?) => {$(
        impl $crate::check::transaction::retire::FixedRetirement for $ty {
            const RETIREMENT_WORK: u64 = 1;
        }

        impl $crate::check::transaction::retire::Retirement for $ty {
            fn retirement_work_in(
                &self,
                budget: &dyn $crate::compiler_control::materialize::Budget,
            ) -> ::std::result::Result<u64, $crate::compiler_control::CompilerError> {
                budget.work(1)?;
                Ok(1)
            }
        }
    )*};
}

pub(in crate::check) use scalars;

pub(in crate::check) trait Retirement {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError>;
}

impl<T> Retirement for Weak<T> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        Ok(1)
    }
}

impl<T: ?Sized> Retirement for &T {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        Ok(1)
    }
}

impl Retirement for Ty {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        Self::retirement_work_in(self, budget)
    }
}

impl<T: Retirement> Retirement for [T] {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        let mut work = 1;
        for value in self {
            work = add(budget, work, value.retirement_work_in(budget)?)?;
        }
        Ok(work)
    }
}

impl<T: Retirement> Retirement for Vec<T> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        self.as_slice().retirement_work_in(budget)
    }
}

impl<T: Retirement> Retirement for Option<T> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        optional_retirement_work(self.as_ref(), budget)
    }
}

impl<A: Retirement, B: Retirement> Retirement for (A, B) {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        let work = add(budget, 1, self.0.retirement_work_in(budget)?)?;
        add(budget, work, self.1.retirement_work_in(budget)?)
    }
}

impl<K: Retirement + Eq + Hash> Retirement for HashSet<K> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        let mut work = 1;
        for value in self {
            work = add(budget, work, value.retirement_work_in(budget)?)?;
        }
        Ok(work)
    }
}

impl Retirement for TraitSet {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        Self::retirement_work_in(self, budget)
    }
}

impl Retirement for Diagnostic {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        let work = add(budget, 1, self.message.retirement_work_in(budget)?)?;
        let work = add(budget, work, self.labels.retirement_work_in(budget)?)?;
        add(budget, work, self.fixits.retirement_work_in(budget)?)
    }
}

impl Retirement for FixIt {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        let work = add(budget, 1, self.message.retirement_work_in(budget)?)?;
        add(budget, work, self.edits.retirement_work_in(budget)?)
    }
}

impl Retirement for TextEdit {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        add(budget, 1, self.replacement.retirement_work_in(budget)?)
    }
}

impl<K: Retirement + Eq + Hash, V: Retirement> Retirement for HashMap<K, V> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        let mut work = 1;
        for (key, value) in self {
            budget.work(1)?;
            work = add(budget, work, 1)?;
            work = add(budget, work, key.retirement_work_in(budget)?)?;
            work = add(budget, work, value.retirement_work_in(budget)?)?;
        }
        Ok(work)
    }
}

impl Retirement for Label {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        add(budget, 1, self.message.retirement_work_in(budget)?)
    }
}

pub(in crate::check) trait FixedRetirement {
    const RETIREMENT_WORK: u64;
}

impl<T> FixedRetirement for Weak<T> {
    const RETIREMENT_WORK: u64 = 1;
}

impl<T: ?Sized> FixedRetirement for &T {
    const RETIREMENT_WORK: u64 = 1;
}

impl<A: FixedRetirement, B: FixedRetirement> FixedRetirement for (A, B) {
    const RETIREMENT_WORK: u64 = 1 + A::RETIREMENT_WORK + B::RETIREMENT_WORK;
}

pub(in crate::check) trait Publication: Retirement {
    const ADMISSION_WORK: u64;
}

impl<T: FixedRetirement + Retirement> Publication for T {
    const ADMISSION_WORK: u64 = T::RETIREMENT_WORK;
}

#[must_use = "publish or explicitly retire the transferred owner"]
pub(in crate::check) struct Transferred<T>(T);

impl<T> Transferred<T> {
    // The owner must already have its abnormal retirement admitted.
    pub(in crate::check) fn from_owned(value: T) -> Self {
        Self(value)
    }

    pub(in crate::check) fn as_ref(&self) -> &T {
        &self.0
    }

    pub(in crate::check) fn as_mut(&mut self) -> &mut T {
        &mut self.0
    }

    pub(in crate::check) fn into_inner(self) -> T {
        self.0
    }
}

impl<T: Retirement> Transferred<T> {
    pub(in crate::check) fn try_continue(
        mut self,
        budget: &dyn Budget,
        continue_with: impl FnOnce(&mut T) -> Result<(), CompilerError>,
    ) -> Result<Self, CompilerError> {
        match continue_with(&mut self.0) {
            Ok(()) => Ok(self),
            Err(error) => Err(reject(budget, self, error)),
        }
    }

    pub(in crate::check) fn finish_in<R: Copy>(
        self,
        budget: &dyn Budget,
        result: Result<R, CompilerError>,
    ) -> Result<R, CompilerError> {
        finish(budget, self.0, result)
    }

    pub(in crate::check) fn retire_in(self, budget: &dyn Budget) -> Result<(), CompilerError> {
        self.finish_in(budget, Ok(()))
    }

    pub(in crate::check) fn reject_in(
        self,
        budget: &dyn Budget,
        error: CompilerError,
    ) -> CompilerError {
        reject_owner(budget, self.0, error)
    }
}

#[must_use]
pub(in crate::check) struct TransferProducer<'budget, T> {
    budget: &'budget dyn Budget,
    permit: RetirementPermit,
    value: PhantomData<fn() -> T>,
}

impl<T: Retirement> TransferProducer<'_, T> {
    pub(in crate::check) fn create(
        self,
        make: impl FnOnce() -> T,
    ) -> Result<Transferred<T>, CompilerError> {
        let value = Transferred(self.permit.create(make).into_inner());
        poll_transfer(self.budget, value)
    }

    pub(in crate::check) fn try_create(
        self,
        make: impl FnOnce() -> Result<T, CompilerError>,
    ) -> Result<Transferred<T>, CompilerError> {
        let value = match self.permit.try_create(make) {
            Ok(value) => Transferred(value.into_inner()),
            Err(error) => {
                self.budget.poll()?;
                return Err(error);
            }
        };
        poll_transfer(self.budget, value)
    }
}

#[must_use = "finish and publish or retire the transferred collection"]
pub(in crate::check) struct TransferredVec<T> {
    values: Prepaid<Append<T>>,
    capacity: u64,
}

impl<T> TransferredVec<T> {
    pub(in crate::check) fn new(budget: &dyn Budget) -> Result<Self, CompilerError> {
        Ok(Self {
            values: RetirementPermit::new(budget, 1)?.create(Append::default),
            capacity: 0,
        })
    }

    #[cfg(test)]
    pub(in crate::check) fn logical_capacity(&self) -> u64 {
        self.capacity
    }

    pub(in crate::check) fn as_slice(&self) -> &[T] {
        self.values.as_ref()
    }

    pub(in crate::check) fn as_mut_slice(&mut self) -> &mut [T] {
        self.values.as_mut()
    }

    pub(in crate::check) fn push(
        &mut self,
        budget: &dyn Budget,
        value: Transferred<T>,
    ) -> Result<(), CompilerError>
    where
        T: Retirement,
    {
        let prepared = match self
            .values
            .as_mut()
            .prepare_push_in(budget, &mut self.capacity)
        {
            Ok(prepared) => prepared,
            Err(error) => return value.finish_in(budget, Err(error)),
        };
        prepared.publish_transferred(value).map(|_| ())
    }

    pub(in crate::check) fn try_push_with(
        &mut self,
        budget: &dyn Budget,
        make: impl FnOnce() -> Result<Transferred<T>, CompilerError>,
    ) -> Result<(), CompilerError>
    where
        T: Retirement,
    {
        self.values
            .as_mut()
            .prepare_push_in(budget, &mut self.capacity)?
            .try_publish_transferred(make)?;
        Ok(())
    }

    pub(in crate::check) fn extend(
        &mut self,
        budget: &dyn Budget,
        values: Transferred<Vec<T>>,
    ) -> Result<(), CompilerError>
    where
        T: Retirement,
    {
        let target: &mut Vec<T> = self.values.as_mut();
        prepare_transferred_vec_extend(budget, target, &mut self.capacity, values)?.publish()
    }

    pub(in crate::check) fn pop_retired_scratch(
        &mut self,
        budget: &dyn Budget,
    ) -> Result<Transferred<Option<T>>, CompilerError>
    where
        T: Retirement,
    {
        let option = RetirementPermit::new(budget, 1)?;
        budget.work(1)?;
        if let Some(value) = self.values.as_ref().last() {
            let retirement = value.retirement_work_in(budget)?;
            budget.work(retirement)?;
        }
        budget.poll()?;
        Ok(Transferred(
            option.create(|| self.values.as_mut().pop()).into_inner(),
        ))
    }

    pub(in crate::check) fn finish(self) -> Transferred<Vec<T>> {
        Transferred(self.values.into_inner().into_inner())
    }
}

impl<T: Retirement> Retirement for TransferredVec<T> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        let mut work = 1;
        for value in self.as_slice() {
            budget.work(1)?;
            work = add(budget, work, value.retirement_work_in(budget)?)?;
        }
        Ok(work)
    }
}

#[must_use]
struct PreparedTransferredVecExtend<'budget, T> {
    budget: &'budget dyn Budget,
    target: &'budget mut Vec<T>,
    capacity: &'budget mut u64,
    initial_capacity: u64,
    next_capacity: u64,
    index: usize,
    values: Transferred<Vec<T>>,
}

impl<T: Retirement> PreparedTransferredVecExtend<'_, T> {
    fn publish(self) -> Result<(), CompilerError> {
        let Self {
            budget,
            target,
            capacity,
            initial_capacity,
            next_capacity,
            index,
            values,
        } = self;
        if let Err(error) = budget.work(1) {
            return values.finish_in(budget, Err(error));
        }
        let values = poll_transfer(budget, values)?;
        assert_eq!(target.len(), index, "changed prepared transferred vector");
        assert_eq!(
            *capacity, initial_capacity,
            "changed prepared transferred-vector capacity"
        );
        debug_assert!(target.capacity() - target.len() >= values.as_ref().len());
        target.extend(values.into_inner());
        *capacity = next_capacity;
        Ok(())
    }
}

#[must_use]
pub(in crate::check) struct DiagnosticProducer<'budget> {
    budget: &'budget dyn Budget,
    permit: RetirementPermit,
    severity: Severity,
    code: &'static str,
    span: Span,
}

impl DiagnosticProducer<'_> {
    pub(in crate::check) fn create(
        self,
        message: fmt::Arguments<'_>,
    ) -> Result<Transferred<Diagnostic>, CompilerError> {
        let budget = self.budget;
        self.try_create(|| format_text(budget, message))
    }

    pub(in crate::check) fn try_create(
        self,
        message: impl FnOnce() -> Result<String, CompilerError>,
    ) -> Result<Transferred<Diagnostic>, CompilerError> {
        let Self {
            budget,
            permit,
            severity,
            code,
            span,
        } = self;
        let diagnostic = match permit.try_create(|| {
            Ok::<_, CompilerError>(Diagnostic {
                code,
                severity,
                span,
                message: message()?,
                labels: Vec::new(),
                fixits: Vec::new(),
            })
        }) {
            Ok(diagnostic) => Transferred(diagnostic.into_inner()),
            Err(error) => {
                budget.poll()?;
                return Err(error);
            }
        };
        poll_transfer(budget, diagnostic)
    }
}

#[must_use]
pub(in crate::check) struct OptionalDiagnosticProducer<'budget> {
    budget: &'budget dyn Budget,
    permit: RetirementPermit,
}

impl OptionalDiagnosticProducer<'_> {
    pub(in crate::check) fn try_create(
        self,
        make: impl FnOnce() -> Result<Option<Transferred<Diagnostic>>, CompilerError>,
    ) -> Result<Transferred<Option<Diagnostic>>, CompilerError> {
        let diagnostic = match make() {
            Ok(diagnostic) => diagnostic,
            Err(error) => {
                self.budget.poll()?;
                return Err(error);
            }
        };
        let diagnostic = Transferred(
            self.permit
                .create(|| diagnostic.map(Transferred::into_inner))
                .into_inner(),
        );
        poll_transfer(self.budget, diagnostic)
    }
}

#[must_use]
pub(in crate::check) struct PreparedDiagnosticAppend<'budget> {
    budget: &'budget dyn Budget,
    capacity: &'budget Cell<u64>,
    initial_capacity: u64,
    next_capacity: u64,
    target: &'budget mut Vec<Diagnostic>,
    index: usize,
}

impl PreparedDiagnosticAppend<'_> {
    pub(in crate::check) fn try_publish(
        self,
        producer: DiagnosticProducer<'_>,
        message: impl FnOnce() -> Result<String, CompilerError>,
    ) -> Result<(), CompilerError> {
        let diagnostic = producer.try_create(message)?;
        self.publish(diagnostic)
    }

    pub(in crate::check) fn publish(
        self,
        diagnostic: Transferred<Diagnostic>,
    ) -> Result<(), CompilerError> {
        let Self {
            budget,
            capacity,
            initial_capacity,
            next_capacity,
            target,
            index,
        } = self;
        let diagnostic = poll_transfer(budget, diagnostic)?;
        assert_eq!(target.len(), index, "changed prepared diagnostic target");
        assert_eq!(
            capacity.get(),
            initial_capacity,
            "changed prepared diagnostic capacity"
        );
        debug_assert!(target.len() < target.capacity());
        target.push(diagnostic.0);
        capacity.set(next_capacity);
        Ok(())
    }
}

#[must_use]
pub(in crate::check) struct PreparedDiagnosticBatch<'budget> {
    budget: &'budget dyn Budget,
    capacity: &'budget Cell<u64>,
    initial_capacity: u64,
    next_capacity: u64,
    target: &'budget mut Vec<Diagnostic>,
    index: usize,
    diagnostics: Transferred<Vec<Diagnostic>>,
}

impl PreparedDiagnosticBatch<'_> {
    pub(in crate::check) fn commit(self) -> Result<(), CompilerError> {
        let Self {
            budget,
            capacity,
            initial_capacity,
            next_capacity,
            target,
            index,
            diagnostics,
        } = self;
        let diagnostics = poll_transfer(budget, diagnostics)?;
        Self {
            budget,
            capacity,
            initial_capacity,
            next_capacity,
            target,
            index,
            diagnostics,
        }
        .commit_after_poll();
        Ok(())
    }

    pub(in crate::check) fn commit_after_poll(self) {
        let Self {
            capacity,
            initial_capacity,
            next_capacity,
            target,
            index,
            diagnostics,
            ..
        } = self;
        assert_eq!(target.len(), index, "changed prepared diagnostic target");
        assert_eq!(
            capacity.get(),
            initial_capacity,
            "changed prepared diagnostic capacity"
        );
        debug_assert!(
            target.capacity() - target.len() >= diagnostics.as_ref().len(),
            "unreserved prepared diagnostic batch"
        );
        target.extend(diagnostics.0);
        capacity.set(next_capacity);
    }
}

scalars!(
    bool,
    u8,
    u32,
    u64,
    usize,
    i32,
    Span,
    ModuleId,
    ConstId,
    FnId,
    BuiltinId,
    StructId,
    EnumId,
    InterfaceId,
    ConformanceId,
    crate::check::effects::EffectId,
    ExprId,
    PatId,
    Trait,
    String
);

pub(in crate::check) fn prepare_transfer<T: Publication>(
    budget: &dyn Budget,
) -> Result<TransferProducer<'_, T>, CompilerError> {
    prepare_transfer_with(budget, T::ADMISSION_WORK)
}

pub(in crate::check) fn prepare_transfer_with<T: Retirement>(
    budget: &dyn Budget,
    retirement_work: u64,
) -> Result<TransferProducer<'_, T>, CompilerError> {
    Ok(TransferProducer {
        budget,
        permit: RetirementPermit::new(budget, retirement_work)?,
        value: PhantomData,
    })
}

pub(in crate::check) fn remap<T: Retirement, U: Retirement>(
    budget: &dyn Budget,
    source: Transferred<T>,
    added_retirement_work: u64,
    map: impl FnOnce(T) -> U,
) -> Result<Transferred<U>, CompilerError> {
    let permit = match RetirementPermit::new(budget, added_retirement_work) {
        Ok(permit) => permit,
        Err(error) => return Err(reject(budget, source, error)),
    };
    let value = Transferred(permit.create(|| map(source.into_inner())).into_inner());
    poll_transfer(budget, value)
}

pub(super) fn poll_transfer<T: Retirement>(
    budget: &dyn Budget,
    value: Transferred<T>,
) -> Result<Transferred<T>, CompilerError> {
    match budget.poll() {
        Ok(()) => Ok(value),
        Err(error) => Err(reject(budget, value, error)),
    }
}

pub(in crate::check) fn prepare_optional_diagnostic(
    budget: &dyn Budget,
) -> Result<OptionalDiagnosticProducer<'_>, CompilerError> {
    budget.work(1)?;
    budget.nodes(1)?;
    Ok(OptionalDiagnosticProducer {
        budget,
        permit: RetirementPermit::new(budget, 1)?,
    })
}

pub(in crate::check) fn publish_optional_diagnostic(
    budget: &dyn Budget,
    capacity: &Cell<u64>,
    target: &mut Vec<Diagnostic>,
    diagnostic: Transferred<Option<Diagnostic>>,
) -> Result<(), CompilerError> {
    if let Err(error) = budget.work(1) {
        return diagnostic.finish_in(budget, Err(error));
    }
    if let Err(error) = budget.poll() {
        return diagnostic.finish_in(budget, Err(error));
    }
    let Some(diagnostic) = diagnostic.into_inner() else {
        return Ok(());
    };
    let diagnostic = Transferred(diagnostic);
    if let Err(error) = budget.work(1) {
        return diagnostic.finish_in(budget, Err(error));
    }
    let prepared = match prepare_diagnostic_append(budget, capacity, target) {
        Ok(prepared) => prepared,
        Err(error) => return diagnostic.finish_in(budget, Err(error)),
    };
    prepared.publish(diagnostic)
}

pub(in crate::check) fn prepare_diagnostic_append<'budget>(
    budget: &'budget dyn Budget,
    capacity: &'budget Cell<u64>,
    target: &'budget mut Vec<Diagnostic>,
) -> Result<PreparedDiagnosticAppend<'budget>, CompilerError> {
    budget.work(1)?;
    let index = target.len();
    let required = index
        .checked_add(1)
        .ok_or_else(|| budget.overflow_error())?;
    let initial_capacity = capacity.get();
    let mut next_capacity = initial_capacity;
    reserve_vec(budget, target, &mut next_capacity, required)?;
    Ok(PreparedDiagnosticAppend {
        budget,
        capacity,
        initial_capacity,
        next_capacity,
        target,
        index,
    })
}

pub(in crate::check) fn prepare_diagnostic_batch<'budget>(
    budget: &'budget dyn Budget,
    capacity: &'budget Cell<u64>,
    target: &'budget mut Vec<Diagnostic>,
    diagnostics: Transferred<Vec<Diagnostic>>,
) -> Result<PreparedDiagnosticBatch<'budget>, CompilerError> {
    let Ok(count) = u64::try_from(diagnostics.as_ref().len()) else {
        let error = budget.overflow_error();
        return Err(reject(budget, diagnostics, error));
    };
    let Some(work) = count.checked_add(1) else {
        let error = budget.overflow_error();
        return Err(reject(budget, diagnostics, error));
    };
    if let Err(error) = budget.work(work) {
        return Err(reject(budget, diagnostics, error));
    }
    let index = target.len();
    let Some(required) = index.checked_add(diagnostics.as_ref().len()) else {
        let error = budget.overflow_error();
        return Err(reject(budget, diagnostics, error));
    };
    let initial_capacity = capacity.get();
    let mut next_capacity = initial_capacity;
    if let Err(error) = reserve_vec(budget, target, &mut next_capacity, required) {
        return Err(reject(budget, diagnostics, error));
    }
    Ok(PreparedDiagnosticBatch {
        budget,
        capacity,
        initial_capacity,
        next_capacity,
        target,
        index,
        diagnostics,
    })
}

pub(in crate::check) fn diagnostic_with(
    budget: &dyn Budget,
    severity: Severity,
    code: &'static str,
    span: Span,
    message: impl FnOnce() -> Result<String, CompilerError>,
) -> Result<Transferred<Diagnostic>, CompilerError> {
    prepare_diagnostic(budget, severity, code, span)?.try_create(message)
}

pub(in crate::check) fn push_lone_fixit(
    budget: &dyn Budget,
    diagnostic: &mut Transferred<Diagnostic>,
    help: fmt::Arguments<'_>,
) -> Result<(), CompilerError> {
    let edits = crate::compiler_control::diagnostics::new_edits(budget)?;
    let mut capacity = 0;
    push_diagnostic_fixit(
        budget,
        diagnostic,
        &mut capacity,
        help,
        edits,
        Applicability::MaybeIncorrect,
    )
}

pub(in crate::check) fn push_diagnostic_fixit(
    budget: &dyn Budget,
    diagnostic: &mut Transferred<Diagnostic>,
    capacity: &mut u64,
    message: fmt::Arguments<'_>,
    edits: Prepaid<Vec<TextEdit>>,
    applicability: Applicability,
) -> Result<(), CompilerError> {
    crate::compiler_control::diagnostics::push_fixit(
        budget,
        &mut diagnostic.0,
        capacity,
        message,
        edits,
        applicability,
    )
}

pub(in crate::check) fn diagnostic(
    budget: &dyn Budget,
    severity: Severity,
    code: &'static str,
    span: Span,
    message: fmt::Arguments<'_>,
) -> Result<Transferred<Diagnostic>, CompilerError> {
    prepare_diagnostic(budget, severity, code, span)?.create(message)
}

pub(in crate::check) fn prepare_diagnostic<'budget>(
    budget: &'budget dyn Budget,
    severity: Severity,
    code: &'static str,
    span: Span,
) -> Result<DiagnosticProducer<'budget>, CompilerError> {
    budget.charge(CompilerUsage {
        work: 1,
        storage: LOGICAL_NODE_BYTES,
        diagnostics: 1,
        ..CompilerUsage::default()
    })?;
    Ok(DiagnosticProducer {
        budget,
        permit: RetirementPermit::new(
            budget,
            crate::compiler_control::diagnostics::EMPTY_DIAGNOSTIC_RETIREMENT,
        )?,
        severity,
        code,
        span,
    })
}

pub(in crate::check) fn admit_fixed<T: FixedRetirement>(
    budget: &dyn Budget,
    make: impl FnOnce() -> T,
) -> Result<T, CompilerError> {
    admit(budget, T::RETIREMENT_WORK, make)
}

pub(in crate::check) fn admit<T>(
    budget: &dyn Budget,
    work: u64,
    make: impl FnOnce() -> T,
) -> Result<T, CompilerError> {
    Ok(RetirementPermit::new(budget, work)?
        .create(make)
        .into_inner())
}

pub(in crate::check) fn try_admit_fixed<T: FixedRetirement>(
    budget: &dyn Budget,
    make: impl FnOnce() -> Result<T, CompilerError>,
) -> Result<T, CompilerError> {
    let value = match RetirementPermit::new(budget, T::RETIREMENT_WORK)?.try_create(make) {
        Ok(value) => value,
        Err(error) => {
            budget.poll()?;
            return Err(error);
        }
    };
    budget.poll()?;
    Ok(value.into_inner())
}

pub(in crate::check) fn finish<T: Retirement, R: Copy>(
    budget: &dyn Budget,
    owner: T,
    result: Result<R, CompilerError>,
) -> Result<R, CompilerError> {
    let result = match result {
        Ok(result) => result,
        Err(error) => return rescue(budget, owner, error),
    };
    let retirement = owner
        .retirement_work_in(budget)
        .and_then(|work| budget.work(work))
        .and_then(|()| budget.poll());
    match retirement {
        Ok(()) => {
            drop(owner);
            Ok(result)
        }
        Err(error) => rescue(budget, owner, error),
    }
}

pub(in crate::check) fn reject_owner<T: Retirement>(
    budget: &dyn Budget,
    owner: T,
    error: CompilerError,
) -> CompilerError {
    let stopped = budget.poll();
    drop(owner);
    stopped.err().unwrap_or(error)
}

pub(in crate::check) fn prepare_frozen_work<const N: usize>(
    budget: &dyn Budget,
    fields: [&dyn Retirement; N],
) -> Result<u64, CompilerError> {
    budget.storage(LOGICAL_SLOT_BYTES)?;
    let owner = RetirementPermit::new(budget, 1)?;
    let work = add(budget, record(budget, fields)?, 1)?;
    budget.work(1)?;
    budget.poll()?;
    Ok(owner.create(|| work).into_inner())
}

pub(in crate::check) fn record<const N: usize>(
    budget: &dyn Budget,
    owned: [&dyn Retirement; N],
) -> Result<u64, CompilerError> {
    budget.work(1)?;
    let mut work = 1;
    for value in owned {
        work = add(budget, work, value.retirement_work_in(budget)?)?;
    }
    Ok(work)
}

pub(in crate::check) fn frozen_work(budget: &dyn Budget, work: u64) -> Result<u64, CompilerError> {
    budget.work(1)?;
    work.retirement_work_in(budget)?;
    budget.poll()?;
    Ok(work)
}

pub(in crate::check) fn optional_retirement_work<T: Retirement + ?Sized>(
    value: Option<&T>,
    budget: &dyn Budget,
) -> Result<u64, CompilerError> {
    budget.work(1)?;
    match value {
        Some(value) => add(budget, 1, value.retirement_work_in(budget)?),
        None => Ok(1),
    }
}

pub(in crate::check) fn add(
    budget: &dyn Budget,
    left: u64,
    right: u64,
) -> Result<u64, CompilerError> {
    left.checked_add(right)
        .ok_or_else(|| budget.overflow_error())
}

fn reject<T: Retirement>(
    budget: &dyn Budget,
    value: Transferred<T>,
    error: CompilerError,
) -> CompilerError {
    value.reject_in(budget, error)
}

fn prepare_transferred_vec_extend<'budget, T: Retirement>(
    budget: &'budget dyn Budget,
    target: &'budget mut Vec<T>,
    capacity: &'budget mut u64,
    values: Transferred<Vec<T>>,
) -> Result<PreparedTransferredVecExtend<'budget, T>, CompilerError> {
    let count = values.as_ref().len();
    let result = (|| {
        let count_work = u64::try_from(count).map_err(|_| budget.overflow_error())?;
        budget.work(count_work)?;
        budget.nodes(count_work)?;
        let index = target.len();
        let required = index
            .checked_add(count)
            .ok_or_else(|| budget.overflow_error())?;
        let initial_capacity = *capacity;
        let mut next_capacity = initial_capacity;
        if count != 0 {
            reserve_vec(budget, target, &mut next_capacity, required)?;
        }
        Ok((index, initial_capacity, next_capacity))
    })();
    match result {
        Ok((index, initial_capacity, next_capacity)) => Ok(PreparedTransferredVecExtend {
            budget,
            target,
            capacity,
            initial_capacity,
            next_capacity,
            index,
            values,
        }),
        Err(error) => Err(reject(budget, values, error)),
    }
}

fn rescue<T, R>(budget: &dyn Budget, owner: T, error: CompilerError) -> Result<R, CompilerError> {
    let stopped = budget.poll();
    drop(owner);
    stopped?;
    Err(error)
}

#[cfg(test)]
mod tests;
