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

pub(in crate::check) trait Retirement {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError>;
}

pub(in crate::check) trait FixedRetirement {
    const RETIREMENT_WORK: u64;
}

pub(in crate::check) trait Publication: Retirement {
    const ADMISSION_WORK: u64;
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

fn reject<T: Retirement>(
    budget: &dyn Budget,
    value: Transferred<T>,
    error: CompilerError,
) -> CompilerError {
    value.reject_in(budget, error)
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

#[must_use]
pub(in crate::check) struct TransferProducer<'a, T> {
    budget: &'a dyn Budget,
    permit: RetirementPermit,
    value: PhantomData<fn() -> T>,
}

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

#[must_use = "finish and publish or retire the transferred collection"]
pub(in crate::check) struct TransferredVec<T> {
    values: Prepaid<Append<T>>,
    capacity: u64,
}

#[must_use]
struct PreparedTransferredVecExtend<'a, T> {
    budget: &'a dyn Budget,
    target: &'a mut Vec<T>,
    capacity: &'a mut u64,
    initial_capacity: u64,
    next_capacity: u64,
    index: usize,
    values: Transferred<Vec<T>>,
}

fn prepare_transferred_vec_extend<'a, T: Retirement>(
    budget: &'a dyn Budget,
    target: &'a mut Vec<T>,
    capacity: &'a mut u64,
    values: Transferred<Vec<T>>,
) -> Result<PreparedTransferredVecExtend<'a, T>, CompilerError> {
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

#[must_use]
pub(in crate::check) struct DiagnosticProducer<'a> {
    budget: &'a dyn Budget,
    permit: RetirementPermit,
    severity: Severity,
    code: &'static str,
    span: Span,
}

pub(in crate::check) fn prepare_diagnostic<'a>(
    budget: &'a dyn Budget,
    severity: Severity,
    code: &'static str,
    span: Span,
) -> Result<DiagnosticProducer<'a>, CompilerError> {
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
pub(in crate::check) struct OptionalDiagnosticProducer<'a> {
    budget: &'a dyn Budget,
    permit: RetirementPermit,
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
pub(in crate::check) struct PreparedDiagnosticAppend<'a> {
    budget: &'a dyn Budget,
    capacity: &'a Cell<u64>,
    initial_capacity: u64,
    next_capacity: u64,
    target: &'a mut Vec<Diagnostic>,
    index: usize,
}

pub(in crate::check) fn prepare_diagnostic_append<'a>(
    budget: &'a dyn Budget,
    capacity: &'a Cell<u64>,
    target: &'a mut Vec<Diagnostic>,
) -> Result<PreparedDiagnosticAppend<'a>, CompilerError> {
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

#[must_use]
pub(in crate::check) struct PreparedDiagnosticBatch<'a> {
    budget: &'a dyn Budget,
    capacity: &'a Cell<u64>,
    initial_capacity: u64,
    next_capacity: u64,
    target: &'a mut Vec<Diagnostic>,
    index: usize,
    diagnostics: Transferred<Vec<Diagnostic>>,
}

pub(in crate::check) fn prepare_diagnostic_batch<'a>(
    budget: &'a dyn Budget,
    capacity: &'a Cell<u64>,
    target: &'a mut Vec<Diagnostic>,
    diagnostics: Transferred<Vec<Diagnostic>>,
) -> Result<PreparedDiagnosticBatch<'a>, CompilerError> {
    let count = match u64::try_from(diagnostics.as_ref().len()) {
        Ok(count) => count,
        Err(_) => {
            let error = budget.overflow_error();
            return Err(reject(budget, diagnostics, error));
        }
    };
    let work = match count.checked_add(1) {
        Some(work) => work,
        None => {
            let error = budget.overflow_error();
            return Err(reject(budget, diagnostics, error));
        }
    };
    if let Err(error) = budget.work(work) {
        return Err(reject(budget, diagnostics, error));
    }
    let index = target.len();
    let required = match index.checked_add(diagnostics.as_ref().len()) {
        Some(required) => required,
        None => {
            let error = budget.overflow_error();
            return Err(reject(budget, diagnostics, error));
        }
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

pub(in crate::check) fn diagnostic(
    budget: &dyn Budget,
    severity: Severity,
    code: &'static str,
    span: Span,
    message: fmt::Arguments<'_>,
) -> Result<Transferred<Diagnostic>, CompilerError> {
    prepare_diagnostic(budget, severity, code, span)?.create(message)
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

pub(in crate::check) fn admit<T>(
    budget: &dyn Budget,
    work: u64,
    make: impl FnOnce() -> T,
) -> Result<T, CompilerError> {
    Ok(RetirementPermit::new(budget, work)?
        .create(make)
        .into_inner())
}

pub(in crate::check) fn admit_fixed<T: FixedRetirement>(
    budget: &dyn Budget,
    make: impl FnOnce() -> T,
) -> Result<T, CompilerError> {
    admit(budget, T::RETIREMENT_WORK, make)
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

fn rescue<T, R>(budget: &dyn Budget, owner: T, error: CompilerError) -> Result<R, CompilerError> {
    let stopped = budget.poll();
    drop(owner);
    stopped?;
    Err(error)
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

pub(in crate::check) fn add(
    budget: &dyn Budget,
    left: u64,
    right: u64,
) -> Result<u64, CompilerError> {
    left.checked_add(right)
        .ok_or_else(|| budget.overflow_error())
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

pub(in crate::check) fn frozen_work(budget: &dyn Budget, work: &u64) -> Result<u64, CompilerError> {
    budget.work(1)?;
    work.retirement_work_in(budget)?;
    budget.poll()?;
    Ok(*work)
}

macro_rules! scalars {
    ($($ty:ty),* $(,)?) => {$(
        impl FixedRetirement for $ty {
            const RETIREMENT_WORK: u64 = 1;
        }

        impl Retirement for $ty {
            fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
                budget.work(1)?;
                Ok(1)
            }
        }
    )*};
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

impl<T> FixedRetirement for Weak<T> {
    const RETIREMENT_WORK: u64 = 1;
}

impl<T> Retirement for Weak<T> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        Ok(1)
    }
}

impl<T: ?Sized> FixedRetirement for &T {
    const RETIREMENT_WORK: u64 = 1;
}

impl<T: ?Sized> Retirement for &T {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        Ok(1)
    }
}

impl Retirement for Ty {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        Ty::retirement_work_in(self, budget)
    }
}

impl<T: Retirement> Retirement for Vec<T> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        let mut work = 1;
        for value in self {
            work = add(budget, work, value.retirement_work_in(budget)?)?;
        }
        Ok(work)
    }
}

impl<T: Retirement> Retirement for Option<T> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        match self {
            Some(value) => add(budget, 1, value.retirement_work_in(budget)?),
            None => Ok(1),
        }
    }
}

impl<A: Retirement, B: Retirement> Retirement for (A, B) {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        let work = add(budget, 1, self.0.retirement_work_in(budget)?)?;
        add(budget, work, self.1.retirement_work_in(budget)?)
    }
}

impl<A: FixedRetirement, B: FixedRetirement> FixedRetirement for (A, B) {
    const RETIREMENT_WORK: u64 = 1 + A::RETIREMENT_WORK + B::RETIREMENT_WORK;
}

impl<T: FixedRetirement + Retirement> Publication for T {
    const ADMISSION_WORK: u64 = T::RETIREMENT_WORK;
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
        TraitSet::retirement_work_in(self, budget)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compiler_control::{
        CompilerControl, CompilerLimits, CompilerProfile, CompilerUsage,
    };
    use std::cell::{Cell, RefCell};
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::rc::Rc;

    struct Owner {
        dropped: Rc<Cell<bool>>,
        work: u64,
    }

    impl Owner {
        fn new(dropped: Rc<Cell<bool>>, work: u64) -> Self {
            Self { dropped, work }
        }
    }

    impl Retirement for Owner {
        fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
            budget.work(1)?;
            Ok(self.work)
        }
    }

    impl Drop for Owner {
        fn drop(&mut self) {
            assert!(!self.dropped.replace(true));
        }
    }

    struct ProbeBudget {
        control: CompilerControl,
        dropped: Rc<Cell<bool>>,
        polls: RefCell<Vec<bool>>,
        panic_at: Option<usize>,
    }

    impl ProbeBudget {
        fn new(dropped: Rc<Cell<bool>>, panic_at: Option<usize>) -> Self {
            Self {
                control: CompilerControl::new(CompilerProfile::default()),
                dropped,
                polls: RefCell::new(Vec::new()),
                panic_at,
            }
        }
    }

    impl Budget for ProbeBudget {
        fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
            self.control.charge(usage)
        }

        fn poll(&self) -> Result<(), CompilerError> {
            let poll = {
                let mut polls = self.polls.borrow_mut();
                polls.push(self.dropped.get());
                polls.len()
            };
            assert_ne!(self.panic_at, Some(poll), "injected retirement panic");
            self.control.poll()
        }

        fn stop_error(&self, error: CompilerError) -> CompilerError {
            self.control.stop_error(error)
        }

        fn overflow_error(&self) -> CompilerError {
            self.control.overflow_error()
        }
    }

    fn admitted_owner(budget: &ProbeBudget, dropped: &Rc<Cell<bool>>) -> Owner {
        admit(budget, 3, || Owner::new(Rc::clone(dropped), 3)).unwrap()
    }

    #[test]
    fn remap_adds_only_the_new_owner_bill_before_mapping() {
        let exact = CompilerControl::new(
            CompilerLimits {
                work: 11,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let dropped = Rc::new(Cell::new(false));
        let mapped = Cell::new(false);
        let source = prepare_transfer_with(&exact, 3)
            .unwrap()
            .create(|| Owner::new(Rc::clone(&dropped), 3))
            .unwrap();
        let owner = remap(&exact, source, 2, |mut owner| {
            mapped.set(true);
            owner.work = 5;
            owner
        })
        .unwrap();
        assert!(mapped.get());
        assert!(!dropped.get());
        owner.retire_in(&exact).unwrap();
        assert!(dropped.get());
        assert_eq!(exact.usage().work, 11);

        let one_under = CompilerControl::new(
            CompilerLimits {
                work: 4,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let dropped = Rc::new(Cell::new(false));
        let mapped = Cell::new(false);
        let source = prepare_transfer_with(&one_under, 3)
            .unwrap()
            .create(|| Owner::new(Rc::clone(&dropped), 3))
            .unwrap();
        assert!(matches!(
            remap(&one_under, source, 2, |owner| {
                mapped.set(true);
                owner
            }),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert!(!mapped.get());
        assert!(dropped.get());
        assert_eq!(one_under.usage().work, 3);
    }

    #[test]
    fn remap_owns_cancellation_and_mapper_panic() {
        let dropped = Rc::new(Cell::new(false));
        let budget = ProbeBudget::new(Rc::clone(&dropped), None);
        let source = Transferred(admitted_owner(&budget, &dropped));
        budget.control.cancel_handle().cancel();
        let mapped = Cell::new(false);
        assert!(matches!(
            remap(&budget, source, 2, |owner| {
                mapped.set(true);
                owner
            }),
            Err(CompilerError::Cancelled)
        ));
        assert!(!mapped.get());
        assert!(dropped.get());

        let dropped = Rc::new(Cell::new(false));
        let budget = ProbeBudget::new(Rc::clone(&dropped), None);
        let source = Transferred(admitted_owner(&budget, &dropped));
        assert!(
            catch_unwind(AssertUnwindSafe(|| {
                let _: Result<Transferred<Owner>, CompilerError> =
                    remap(&budget, source, 2, |_| panic!("injected remap panic"));
            }))
            .is_err()
        );
        assert!(dropped.get());
    }

    #[test]
    fn remap_final_poll_never_publishes_on_error_cancel_or_panic() {
        for stop in [PollStop::Error, PollStop::Cancel, PollStop::Panic] {
            let dropped = Rc::new(Cell::new(false));
            let budget = StopAtPollBudget::new(3, stop);
            let source =
                Transferred(admit(&budget, 3, || Owner::new(Rc::clone(&dropped), 3)).unwrap());
            let mapped = Cell::new(false);
            let result = catch_unwind(AssertUnwindSafe(|| {
                remap(&budget, source, 2, |mut owner| {
                    mapped.set(true);
                    owner.work = 5;
                    owner
                })
            }));

            match (stop, result) {
                (PollStop::Error, Ok(result)) => {
                    assert!(matches!(result, Err(CompilerError::Invalidated)));
                }
                (PollStop::Cancel, Ok(result)) => {
                    assert!(matches!(result, Err(CompilerError::Cancelled)));
                }
                (PollStop::Panic, Err(_)) => {}
                _ => panic!("unexpected remap publication outcome"),
            }
            assert!(mapped.get());
            assert!(dropped.get());
            assert_eq!(
                budget.polls.get(),
                if matches!(stop, PollStop::Panic) {
                    3
                } else {
                    4
                }
            );
        }
    }

    #[test]
    fn finish_charges_exact_retirement_before_drop_and_publication() {
        let dropped = Rc::new(Cell::new(false));
        let budget = ProbeBudget::new(Rc::clone(&dropped), None);
        let owner = admitted_owner(&budget, &dropped);

        assert_eq!(finish(&budget, owner, Ok(17)), Ok(17));
        assert_eq!(
            budget.control.usage(),
            CompilerUsage {
                work: 7,
                ..CompilerUsage::default()
            }
        );
        assert_eq!(budget.polls.borrow().as_slice(), [false, false]);
        assert!(dropped.get());
    }

    #[test]
    fn finish_rescues_prepaid_owner_and_preserves_sticky_stop() {
        let dropped = Rc::new(Cell::new(false));
        let budget = ProbeBudget::new(Rc::clone(&dropped), None);
        let owner = admitted_owner(&budget, &dropped);

        assert_eq!(
            finish::<_, ()>(&budget, owner, Err(CompilerError::AllocationFailed)),
            Err(CompilerError::AllocationFailed)
        );
        assert_eq!(budget.control.usage().work, 3);
        assert_eq!(budget.polls.borrow().as_slice(), [false, false]);
        assert!(dropped.get());

        let dropped = Rc::new(Cell::new(false));
        let budget = ProbeBudget::new(Rc::clone(&dropped), None);
        let owner = admitted_owner(&budget, &dropped);
        budget.control.cancel_handle().cancel();

        assert_eq!(
            finish::<_, ()>(&budget, owner, Err(CompilerError::AllocationFailed)),
            Err(CompilerError::Cancelled)
        );
        assert_eq!(budget.control.usage().work, 3);
        assert_eq!(budget.polls.borrow().as_slice(), [false, false]);
        assert!(dropped.get());
    }

    #[test]
    fn transferred_rejection_returns_the_sticky_error_and_always_drops() {
        let dropped = Rc::new(Cell::new(false));
        let budget = ProbeBudget::new(Rc::clone(&dropped), None);
        let owner = Transferred(admitted_owner(&budget, &dropped));
        assert_eq!(
            owner.reject_in(&budget, CompilerError::AllocationFailed),
            CompilerError::AllocationFailed
        );
        assert!(dropped.get());

        let dropped = Rc::new(Cell::new(false));
        let budget = ProbeBudget::new(Rc::clone(&dropped), None);
        let owner = Transferred(admitted_owner(&budget, &dropped));
        budget.control.cancel_handle().cancel();
        assert_eq!(
            owner.reject_in(&budget, CompilerError::AllocationFailed),
            CompilerError::Cancelled
        );
        assert!(dropped.get());

        let dropped = Rc::new(Cell::new(false));
        let budget = ProbeBudget::new(Rc::clone(&dropped), Some(2));
        let owner = Transferred(admitted_owner(&budget, &dropped));
        assert!(
            catch_unwind(AssertUnwindSafe(
                || owner.reject_in(&budget, CompilerError::AllocationFailed,)
            ))
            .is_err()
        );
        assert!(dropped.get());
    }

    #[test]
    fn finish_unwinds_prepaid_owner_when_final_poll_panics() {
        let dropped = Rc::new(Cell::new(false));
        let budget = ProbeBudget::new(Rc::clone(&dropped), Some(2));
        let owner = admitted_owner(&budget, &dropped);

        assert!(catch_unwind(AssertUnwindSafe(|| finish(&budget, owner, Ok(17)))).is_err());
        assert_eq!(budget.control.usage().work, 7);
        assert_eq!(budget.polls.borrow().as_slice(), [false, false]);
        assert!(dropped.get());
    }

    #[test]
    fn transferred_continuation_owns_success_error_cancel_and_panic() {
        let dropped = Rc::new(Cell::new(false));
        let budget = ProbeBudget::new(Rc::clone(&dropped), None);
        let owner = Transferred(admitted_owner(&budget, &dropped));
        let owner = owner
            .try_continue(&budget, |owner| {
                owner.work = 3;
                Ok(())
            })
            .unwrap();
        assert!(!dropped.get());
        owner.retire_in(&budget).unwrap();
        assert!(dropped.get());
        assert_eq!(budget.control.usage().work, 7);

        let dropped = Rc::new(Cell::new(false));
        let budget = ProbeBudget::new(Rc::clone(&dropped), None);
        let owner = Transferred(admitted_owner(&budget, &dropped));
        assert!(matches!(
            owner.try_continue(&budget, |_| Err(CompilerError::AllocationFailed)),
            Err(CompilerError::AllocationFailed)
        ));
        assert!(dropped.get());
        assert_eq!(budget.control.usage().work, 3);

        let dropped = Rc::new(Cell::new(false));
        let budget = ProbeBudget::new(Rc::clone(&dropped), None);
        let owner = Transferred(admitted_owner(&budget, &dropped));
        assert!(matches!(
            owner.try_continue(&budget, |_| {
                budget.control.cancel_handle().cancel();
                Err(CompilerError::AllocationFailed)
            }),
            Err(CompilerError::Cancelled)
        ));
        assert!(dropped.get());
        assert_eq!(budget.control.usage().work, 3);

        let dropped = Rc::new(Cell::new(false));
        let budget = ProbeBudget::new(Rc::clone(&dropped), None);
        let owner = Transferred(admitted_owner(&budget, &dropped));
        assert!(
            catch_unwind(AssertUnwindSafe(|| owner.try_continue(&budget, |_| {
                panic!("injected continuation panic")
            })))
            .is_err()
        );
        assert!(dropped.get());
        assert_eq!(budget.control.usage().work, 3);
    }

    #[derive(Clone, Copy)]
    enum PollStop {
        Error,
        Cancel,
        Panic,
    }

    struct StopAtPollBudget {
        control: CompilerControl,
        stop_at: usize,
        stop: PollStop,
        polls: Cell<usize>,
    }

    impl StopAtPollBudget {
        fn new(stop_at: usize, stop: PollStop) -> Self {
            Self {
                control: CompilerControl::new(CompilerProfile::default()),
                stop_at,
                stop,
                polls: Cell::new(0),
            }
        }
    }

    impl Budget for StopAtPollBudget {
        fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
            self.control.charge(usage)
        }

        fn poll(&self) -> Result<(), CompilerError> {
            let poll = self.polls.get() + 1;
            self.polls.set(poll);
            if poll == self.stop_at {
                return match self.stop {
                    PollStop::Error => Err(self.control.stop_error(CompilerError::Invalidated)),
                    PollStop::Cancel => {
                        self.control.cancel_handle().cancel();
                        self.control.poll()
                    }
                    PollStop::Panic => panic!("injected publication panic"),
                };
            }
            self.control.poll()
        }

        fn stop_error(&self, error: CompilerError) -> CompilerError {
            self.control.stop_error(error)
        }

        fn overflow_error(&self) -> CompilerError {
            self.control.overflow_error()
        }
    }

    fn publish_number_and_retire(
        budget: &dyn Budget,
        built: &Cell<bool>,
    ) -> Result<(), CompilerError> {
        let mut values = TransferredVec::new(budget)?;
        values.try_push_with(budget, || {
            built.set(true);
            prepare_transfer::<u32>(budget)?.create(|| 17)
        })?;
        assert_eq!(values.values.as_mut().as_slice(), &[17]);
        assert_eq!(values.capacity, 4);
        values.finish().retire_in(budget)
    }

    #[test]
    fn transferred_vec_try_push_with_has_exact_and_one_under_accounting() {
        let exact = CompilerControl::new(
            CompilerLimits {
                work: 7,
                storage: 96,
                diagnostics: 0,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let built = Cell::new(false);
        assert_eq!(publish_number_and_retire(&exact, &built), Ok(()));
        assert!(built.get());
        assert_eq!(
            exact.usage(),
            CompilerUsage {
                work: 7,
                storage: 96,
                ..CompilerUsage::default()
            }
        );

        let retirement_one_under = CompilerControl::new(
            CompilerLimits {
                work: 6,
                storage: 96,
                diagnostics: 0,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let built = Cell::new(false);
        assert!(matches!(
            publish_number_and_retire(&retirement_one_under, &built),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert!(built.get());

        for storage in [63, 95] {
            let budget = CompilerControl::new(
                CompilerLimits {
                    work: 7,
                    storage,
                    diagnostics: 0,
                    ..CompilerLimits::V1
                }
                .validate()
                .unwrap(),
            );
            let built = Cell::new(false);
            assert!(matches!(
                publish_number_and_retire(&budget, &built),
                Err(CompilerError::BudgetExceeded { .. })
            ));
            assert!(!built.get());
        }
    }

    fn push_pop_and_retire(
        budget: &dyn Budget,
        built: &Cell<bool>,
    ) -> Result<Option<u32>, CompilerError> {
        let mut values = TransferredVec::new(budget)?;
        values.try_push_with(budget, || {
            prepare_transfer::<u32>(budget)?.create(|| {
                built.set(true);
                17
            })
        })?;
        let value = values.pop_retired_scratch(budget)?.into_inner();
        values.finish().retire_in(budget)?;
        Ok(value)
    }

    #[test]
    fn transferred_vec_pop_retires_after_exact_preparation() {
        let exact = CompilerControl::new(
            CompilerLimits {
                work: 9,
                storage: 96,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let built = Cell::new(false);
        assert_eq!(push_pop_and_retire(&exact, &built), Ok(Some(17)));
        assert!(built.get());
        assert_eq!(
            exact.usage(),
            CompilerUsage {
                work: 9,
                storage: 96,
                ..CompilerUsage::default()
            }
        );

        for (work, storage, built) in [(8, 96, true), (9, 95, false)] {
            let budget = CompilerControl::new(
                CompilerLimits {
                    work,
                    storage,
                    ..CompilerLimits::V1
                }
                .validate()
                .unwrap(),
            );
            let was_built = Cell::new(false);
            assert!(matches!(
                push_pop_and_retire(&budget, &was_built),
                Err(CompilerError::BudgetExceeded { .. })
            ));
            assert_eq!(was_built.get(), built);
        }
    }

    #[test]
    fn transferred_vec_pop_keeps_the_value_on_error_cancel_or_panic() {
        for stop in [PollStop::Error, PollStop::Cancel, PollStop::Panic] {
            let budget = StopAtPollBudget::new(7, stop);
            let mut values = TransferredVec::new(&budget).unwrap();
            values
                .try_push_with(&budget, || prepare_transfer::<u32>(&budget)?.create(|| 17))
                .unwrap();
            let result = catch_unwind(AssertUnwindSafe(|| values.pop_retired_scratch(&budget)));

            match (stop, result) {
                (PollStop::Error, Ok(result)) => {
                    assert!(matches!(result, Err(CompilerError::Invalidated)));
                }
                (PollStop::Cancel, Ok(result)) => {
                    assert!(matches!(result, Err(CompilerError::Cancelled)));
                }
                (PollStop::Panic, Err(_)) => {}
                _ => panic!("unexpected pop outcome"),
            }
            assert_eq!(values.as_slice(), [17]);
            assert_eq!(values.capacity, 4);
            assert_eq!(
                budget.control.usage(),
                CompilerUsage {
                    work: 7,
                    storage: 96,
                    ..CompilerUsage::default()
                }
            );
        }
    }

    #[test]
    fn transferred_vec_final_poll_never_publishes_on_error_cancel_or_panic() {
        for stop in [PollStop::Error, PollStop::Cancel, PollStop::Panic] {
            let budget = StopAtPollBudget::new(5, stop);
            let mut values = TransferredVec::new(&budget).unwrap();
            let result = catch_unwind(AssertUnwindSafe(|| {
                values.try_push_with(&budget, || prepare_transfer::<u32>(&budget)?.create(|| 17))
            }));

            match (stop, result) {
                (PollStop::Error, Ok(result)) => {
                    assert_eq!(result, Err(CompilerError::Invalidated));
                }
                (PollStop::Cancel, Ok(result)) => {
                    assert_eq!(result, Err(CompilerError::Cancelled));
                }
                (PollStop::Panic, Err(_)) => {}
                _ => panic!("unexpected publication outcome"),
            }
            assert!(values.values.as_mut().is_empty());
            assert_eq!(values.capacity, 0);
            assert_eq!(
                budget.polls.get(),
                if matches!(stop, PollStop::Panic) {
                    5
                } else {
                    6
                }
            );
            assert_eq!(
                budget.control.usage(),
                CompilerUsage {
                    work: 3,
                    storage: 96,
                    ..CompilerUsage::default()
                }
            );
        }
    }

    #[test]
    fn transferred_vec_push_retires_its_carrier_when_slot_preparation_stops() {
        for stop in [PollStop::Error, PollStop::Cancel, PollStop::Panic] {
            let budget = StopAtPollBudget::new(4, stop);
            let mut values = TransferredVec::new(&budget).unwrap();
            let value = prepare_transfer::<u32>(&budget)
                .unwrap()
                .create(|| 17)
                .unwrap();
            let result = catch_unwind(AssertUnwindSafe(|| values.push(&budget, value)));

            match (stop, result) {
                (PollStop::Error, Ok(result)) => {
                    assert_eq!(result, Err(CompilerError::Invalidated));
                }
                (PollStop::Cancel, Ok(result)) => {
                    assert_eq!(result, Err(CompilerError::Cancelled));
                }
                (PollStop::Panic, Err(_)) => {}
                _ => panic!("unexpected slot preparation outcome"),
            }
            assert!(values.values.as_mut().is_empty());
            assert_eq!(values.capacity, 0);
            assert_eq!(
                budget.polls.get(),
                if matches!(stop, PollStop::Panic) {
                    4
                } else {
                    5
                }
            );
            assert_eq!(
                budget.control.usage(),
                CompilerUsage {
                    work: 3,
                    storage: 96,
                    ..CompilerUsage::default()
                }
            );
        }
    }

    #[test]
    fn diagnostic_producer_admits_quota_before_calling_the_message_builder() {
        for (work, storage, diagnostics, succeeds) in [
            (13, 64, 1, true),
            (4, 64, 1, false),
            (13, 63, 1, false),
            (13, 64, 0, false),
        ] {
            let budget = CompilerControl::new(
                CompilerLimits {
                    work,
                    storage,
                    diagnostics,
                    ..CompilerLimits::V1
                }
                .validate()
                .unwrap(),
            );
            let built = Cell::new(false);
            let result = prepare_diagnostic(&budget, Severity::Error, "fixture", Span::new(0, 1))
                .and_then(|producer| {
                    producer.try_create(|| {
                        built.set(true);
                        Ok(String::new())
                    })
                });
            if succeeds {
                let diagnostic = result.unwrap();
                assert_eq!(diagnostic.as_ref().message, "");
                assert_eq!(
                    budget.usage(),
                    CompilerUsage {
                        work: 5,
                        storage: 64,
                        diagnostics: 1,
                        ..CompilerUsage::default()
                    }
                );
                diagnostic.retire_in(&budget).unwrap();
                assert_eq!(budget.usage().work, 13);
            } else {
                assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            }
            assert_eq!(built.get(), succeeds);
        }
    }

    #[test]
    fn diagnostic_producer_preserves_error_cancel_and_panic_from_the_message_builder() {
        let error_budget = CompilerControl::new(CompilerProfile::default());
        let error = prepare_diagnostic(&error_budget, Severity::Error, "fixture", Span::new(0, 1))
            .unwrap()
            .try_create(|| Err(CompilerError::Invalidated));
        assert!(matches!(error, Err(CompilerError::Invalidated)));

        let cancel_budget = CompilerControl::new(CompilerProfile::default());
        let cancel = cancel_budget.cancel_handle();
        let cancelled =
            prepare_diagnostic(&cancel_budget, Severity::Error, "fixture", Span::new(0, 1))
                .unwrap()
                .try_create(|| {
                    cancel.cancel();
                    Err(CompilerError::Invalidated)
                });
        assert!(matches!(cancelled, Err(CompilerError::Cancelled)));

        let panic_budget = CompilerControl::new(CompilerProfile::default());
        let panicked = catch_unwind(AssertUnwindSafe(|| {
            prepare_diagnostic(&panic_budget, Severity::Error, "fixture", Span::new(0, 1))
                .unwrap()
                .try_create(|| panic!("message builder"))
        }));
        assert!(panicked.is_err());

        for budget in [&error_budget, &cancel_budget, &panic_budget] {
            assert_eq!(
                budget.usage(),
                CompilerUsage {
                    work: 5,
                    storage: 64,
                    diagnostics: 1,
                    ..CompilerUsage::default()
                }
            );
        }
    }

    fn create_optional_none(
        budget: &dyn Budget,
    ) -> Result<Transferred<Option<Diagnostic>>, CompilerError> {
        prepare_optional_diagnostic(budget)?.try_create(|| Ok(None))
    }

    #[test]
    fn optional_diagnostic_producer_has_exact_and_one_under_shell_accounting() {
        let exact = CompilerControl::new(
            CompilerLimits {
                work: 4,
                storage: 64,
                diagnostics: 0,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        create_optional_none(&exact)
            .unwrap()
            .retire_in(&exact)
            .unwrap();
        assert_eq!(
            exact.usage(),
            CompilerUsage {
                work: 4,
                storage: 64,
                ..CompilerUsage::default()
            }
        );

        let work_one_under = CompilerControl::new(
            CompilerLimits {
                work: 3,
                storage: 64,
                diagnostics: 0,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        assert!(matches!(
            create_optional_none(&work_one_under)
                .and_then(|diagnostic| diagnostic.retire_in(&work_one_under)),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert_eq!(
            work_one_under.usage(),
            CompilerUsage {
                work: 3,
                storage: 64,
                ..CompilerUsage::default()
            }
        );

        let storage_one_under = CompilerControl::new(
            CompilerLimits {
                work: 4,
                storage: 63,
                diagnostics: 0,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        assert!(matches!(
            create_optional_none(&storage_one_under),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert_eq!(
            storage_one_under.usage(),
            CompilerUsage {
                work: 1,
                ..CompilerUsage::default()
            }
        );
    }

    #[test]
    fn optional_diagnostic_final_poll_owns_error_cancel_and_panic() {
        for stop in [PollStop::Error, PollStop::Cancel, PollStop::Panic] {
            let budget = StopAtPollBudget::new(2, stop);
            let result = catch_unwind(AssertUnwindSafe(|| create_optional_none(&budget)));
            match (stop, result) {
                (PollStop::Error, Ok(result)) => {
                    assert!(matches!(result, Err(CompilerError::Invalidated)));
                }
                (PollStop::Cancel, Ok(result)) => {
                    assert!(matches!(result, Err(CompilerError::Cancelled)));
                }
                (PollStop::Panic, Err(_)) => {}
                _ => panic!("unexpected optional diagnostic outcome"),
            }
            assert_eq!(
                budget.control.usage(),
                CompilerUsage {
                    work: 2,
                    storage: 64,
                    ..CompilerUsage::default()
                }
            );
            assert_eq!(
                budget.polls.get(),
                if matches!(stop, PollStop::Panic) {
                    2
                } else {
                    3
                }
            );
        }
    }

    #[test]
    fn optional_diagnostic_builder_preserves_error_cancel_and_panic() {
        let error_budget = CompilerControl::new(CompilerProfile::default());
        let error = prepare_optional_diagnostic(&error_budget)
            .unwrap()
            .try_create(|| Err(CompilerError::Invalidated));
        assert!(matches!(error, Err(CompilerError::Invalidated)));

        let cancel_budget = CompilerControl::new(CompilerProfile::default());
        let cancel = cancel_budget.cancel_handle();
        let cancelled = prepare_optional_diagnostic(&cancel_budget)
            .unwrap()
            .try_create(|| {
                cancel.cancel();
                Err(CompilerError::Invalidated)
            });
        assert!(matches!(cancelled, Err(CompilerError::Cancelled)));

        let panic_budget = CompilerControl::new(CompilerProfile::default());
        let panicked = catch_unwind(AssertUnwindSafe(|| {
            prepare_optional_diagnostic(&panic_budget)
                .unwrap()
                .try_create(|| panic!("optional diagnostic builder"))
        }));
        assert!(panicked.is_err());

        for budget in [&error_budget, &cancel_budget, &panic_budget] {
            assert_eq!(
                budget.usage(),
                CompilerUsage {
                    work: 2,
                    storage: 64,
                    ..CompilerUsage::default()
                }
            );
        }
    }
}
