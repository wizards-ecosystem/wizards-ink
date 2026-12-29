use crate::ast::ExprKind;
use crate::check::transaction::retire;
use crate::check::{ArgSource, CallRes, CallTarget, InoutMode, InoutSource};
use crate::compiler_control::CompilerError;
use wizir::ids::ExprId;

use super::storage::{Ownership, Path, Result};
use super::{PlaceRoot, Walk, owned_vec, push_scalar};

pub(super) enum ReceiverPassing {
    Value,
    Inout,
    CallableField,
}

impl Walk<'_> {
    pub(super) fn check_transfer_args(&mut self, call: ExprId) -> Result<()> {
        self.budget.lookup(4)?;
        let Some(resolution) = self.tables.call_resolutions.get(&call) else {
            return Ok(());
        };
        let params = match resolution.target {
            CallTarget::Fn(id) => &self.world.fn_info(id).params,
            CallTarget::Requirement {
                interface,
                requirement,
                ..
            } => &self.world.interface_info(interface).requirements[requirement as usize].params,
            _ => return Ok(()),
        };
        for (index, param) in params.iter().enumerate() {
            self.budget.work(1)?;
            if !param.transfer {
                continue;
            }
            let Some(source) = resolution.args.get(index) else {
                continue;
            };
            let value = match (self.expr_kind(call)?, source) {
                (
                    ExprKind::Call { args, .. } | ExprKind::MethodCall { args, .. },
                    ArgSource::Given(at),
                ) => args.get(*at as usize).map(|arg| arg.value),
                (ExprKind::MethodCall { base, .. }, ArgSource::Receiver) => Some(*base),
                _ => None,
            };
            let Some(value) = value else {
                continue;
            };
            let Some(unsafe_value) = self.crossing().transferable(value)? else {
                continue;
            };
            let span = self.expr_span(unsafe_value)?;
            if unsafe_value == value {
                self.report_fixit(
                    "transfer-capture",
                    span,
                    "this callback has no proof that it can cross into a task",
                    "pass a closure that captures only transferable data, or forward a `transfer fn` parameter",
                )?;
            } else {
                self.report_fixit(
                    "transfer-capture",
                    span,
                    "this callback captures a value that cannot cross into a task",
                    "capture only `Copy + Transfer` data, and pass authority as a separately delegated argument",
                )?;
            }
        }
        Ok(())
    }

    /// Exclusive access begins after every argument, so a place an argument moved is gone.
    pub(super) fn check_access(&mut self, call: ExprId) -> Result<()> {
        self.budget.lookup(4)?;
        let Some(resolution) = self.tables.call_resolutions.get(&call) else {
            return Ok(());
        };
        let own_loans = self.read_loans.len() - self.call_read_loans(call)?;
        for source in &resolution.args {
            self.budget.work(1)?;
            let Some(place) = self.writeback_argument(call, *source)? else {
                continue;
            };
            self.check_argument_access(place, own_loans)?;
        }
        Ok(())
    }

    /// An update moves its base whole, so replacing a linear field would drop its live value.
    pub(super) fn check_update(&mut self, call: ExprId) -> Result<()> {
        self.budget.lookup(4)?;
        if !self
            .tables
            .call_resolutions
            .get(&call)
            .is_some_and(|resolution| matches!(resolution.target, CallTarget::StructUpdate(_)))
        {
            return Ok(());
        }
        let (ExprKind::Call { args, .. } | ExprKind::MethodCall { args, .. }) =
            self.expr_kind(call)?
        else {
            return Ok(());
        };
        for arg in args.iter().skip(1) {
            self.budget.work(1)?;
            if self.linear_ty(arg.value)?.is_some() {
                let span = self.expr_span(arg.value)?;
                self.report_fixit(
                    "resource-overwritten",
                    span,
                    "this update would replace a linear field of its base, which is still live",
                    "construct the value with every field, or update only fields that are not linear",
                )?;
            }
        }
        Ok(())
    }

    /// A field place whose root a later argument moved is skipped; `check_access` already refused it.
    pub(super) fn record_writebacks(&mut self, call: ExprId) -> Result<()> {
        self.budget.lookup(4)?;
        let Some(resolution) = self.tables.call_resolutions.get(&call) else {
            return Ok(());
        };
        if !self.has_writebacks(call, resolution)? {
            return Ok(());
        }
        let original = self.state.copy_in(self.budget)?;
        let mut taken = owned_vec(self.budget)?;
        let result = self.plan_writebacks(call, resolution, &mut taken);
        let result = retire::finish(self.budget, taken, result);
        match result {
            Ok(()) => self.set_state(original),
            Err(error) => retire::finish(self.budget, original, Err(error)),
        }
    }

    pub(super) fn receiver_mutates(&self, expr: ExprId) -> Result<bool> {
        self.budget.lookup(4)?;
        let Some(resolution) = self.tables.call_resolutions.get(&expr) else {
            return Ok(false);
        };
        for source in &resolution.inout_sources {
            self.budget.work(1)?;
            self.budget.lookup(4)?;
            if matches!(
                resolution.args.get(source.param as usize),
                Some(crate::check::ArgSource::Receiver)
            ) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(super) fn receiver_reads(&self, expr: ExprId) -> Result<bool> {
        self.budget.lookup(4)?;
        let Some(resolution) = self.tables.call_resolutions.get(&expr) else {
            return Ok(false);
        };
        for (param, source) in resolution.args.iter().enumerate() {
            self.budget.work(1)?;
            if matches!(source, crate::check::ArgSource::Receiver) {
                return Ok(self.world.param_is_read(&resolution.target, param));
            }
        }
        Ok(false)
    }

    /// Whether the call's written argument `index` is passed to a `read` parameter.
    pub(super) fn argument_reads(&self, expr: ExprId, index: usize) -> Result<bool> {
        self.budget.lookup(4)?;
        let Some(resolution) = self.tables.call_resolutions.get(&expr) else {
            return Ok(false);
        };
        for (param, source) in resolution.args.iter().enumerate() {
            self.budget.work(1)?;
            if matches!(source, crate::check::ArgSource::Given(given) if *given as usize == index) {
                return Ok(self.world.param_is_read(&resolution.target, param));
            }
        }
        Ok(false)
    }

    pub(super) fn receiver_passing(&self, expr: ExprId) -> Result<ReceiverPassing> {
        self.budget.lookup(4)?;
        let Some(resolution) = self.tables.call_resolutions.get(&expr) else {
            return Ok(ReceiverPassing::Value);
        };
        let inout = match &resolution.target {
            CallTarget::Fn(id) => {
                self.budget.lookup(4)?;
                self.world
                    .fn_info(*id)
                    .params
                    .first()
                    .is_some_and(|parameter| parameter.inout)
            }
            CallTarget::Builtin(id) => {
                self.budget.lookup(4)?;
                self.world.builtin(*id).written.first_inout
            }
            CallTarget::Requirement {
                interface,
                requirement,
                ..
            } => {
                self.budget.lookup(4)?;
                self.world.interface_info(*interface).requirements[*requirement as usize]
                    .params
                    .first()
                    .is_some_and(|parameter| parameter.inout)
            }
            CallTarget::Value => return Ok(ReceiverPassing::CallableField),
            CallTarget::StructCtor(_) | CallTarget::StructUpdate(_) | CallTarget::Variant(..) => {
                false
            }
        };
        Ok(if inout {
            ReceiverPassing::Inout
        } else {
            ReceiverPassing::Value
        })
    }

    fn writeback_argument(
        &self,
        call: ExprId,
        source: crate::check::ArgSource,
    ) -> Result<Option<ExprId>> {
        let (receiver, args) = match self.expr_kind(call)? {
            ExprKind::Call { args, .. } => (None, args),
            ExprKind::MethodCall { base, args, .. } => (Some(*base), args),
            _ => return Err(self.budget.stop_error(CompilerError::Invalidated)),
        };
        match source {
            crate::check::ArgSource::Receiver
                if matches!(self.receiver_passing(call)?, ReceiverPassing::Inout) =>
            {
                Ok(receiver)
            }
            crate::check::ArgSource::Given(index) => {
                self.budget.lookup(4)?;
                let arg = args
                    .get(index as usize)
                    .ok_or_else(|| self.budget.stop_error(CompilerError::Invalidated))?;
                Ok(arg.by_ref.then_some(arg.value))
            }
            _ => Ok(None),
        }
    }

    fn check_argument_access(&mut self, mut place: ExprId, own_loans: usize) -> Result<()> {
        let span = self.expr_span(place)?;
        loop {
            if let Some((root, path)) = self.place(place)? {
                let result = match root {
                    PlaceRoot::Local(slot) => {
                        self.read_path(slot, path.as_slice(), span).and_then(|()| {
                            self.check_read_loans(own_loans, slot, path.as_slice(), span)
                        })
                    }
                    PlaceRoot::Capture => Ok(()),
                };
                path.finish(self.budget)?;
                return result;
            }
            match self.expr_kind(place)? {
                ExprKind::Index { base, .. } | ExprKind::Field { base, .. } => place = *base,
                _ => return Ok(()),
            }
        }
    }

    fn has_writebacks(&self, call: ExprId, resolution: &CallRes) -> Result<bool> {
        let mut count = 0usize;
        for (param, source) in resolution.args.iter().enumerate() {
            self.budget.work(1)?;
            if self.writeback_argument(call, *source)?.is_some() {
                let fact = resolution
                    .inout_sources
                    .get(count)
                    .ok_or_else(|| self.budget.stop_error(CompilerError::Invalidated))?;
                if fact.param as usize != param {
                    return Err(self.budget.stop_error(CompilerError::Invalidated));
                }
                count += 1;
            }
        }
        if count != resolution.inout_sources.len() {
            return Err(self.budget.stop_error(CompilerError::Invalidated));
        }
        Ok(count > 0)
    }

    fn plan_writebacks(
        &mut self,
        call: ExprId,
        resolution: &CallRes,
        taken: &mut Vec<bool>,
    ) -> Result<()> {
        for slot in &self.block_slots {
            self.budget.work(1)?;
            if self
                .state
                .get(self.budget, *slot)?
                .is_some_and(|status| matches!(status.ownership, Ownership::Borrowed))
            {
                let live = Ownership::live(self.budget)?;
                self.state
                    .get_mut(self.budget, *slot)?
                    .expect("frame parameter")
                    .replace_ownership(self.budget, live)?;
            }
        }
        let mut taken_capacity = 0;
        for fact in &resolution.inout_sources {
            self.budget.work(1)?;
            let took = self.take_writeback(call, resolution, fact)?;
            push_scalar(self.budget, taken, &mut taken_capacity, || took)?;
        }
        let mut ordinal = 0u32;
        for source in &resolution.args {
            self.budget.work(1)?;
            let Some(expr) = self.writeback_argument(call, *source)? else {
                continue;
            };
            let drops = self.live_drops(&[])?;
            self.writeback_drops
                .set(self.budget, (call, ordinal), drops)?;
            ordinal = ordinal
                .checked_add(1)
                .ok_or_else(|| self.budget.overflow_error())?;
            if resolution.inout_sources[(ordinal - 1) as usize].mode == InoutMode::Move
                && taken[(ordinal - 1) as usize]
                && let Some((slot, path)) = self.owned_writeback_place(expr)?
            {
                let result = self.restore_path(slot, path.as_slice(), expr);
                path.finish(self.budget)?;
                result?;
            }
        }
        Ok(())
    }

    fn take_writeback(
        &mut self,
        call: ExprId,
        resolution: &CallRes,
        fact: &InoutSource,
    ) -> Result<bool> {
        if fact.mode == InoutMode::Copy {
            return Ok(false);
        }
        let Some(expr) = self.writeback_argument(call, resolution.args[fact.param as usize])?
        else {
            return Ok(false);
        };
        let Some((slot, path)) = self.owned_writeback_place(expr)? else {
            return Ok(false);
        };
        let span = self.expr_span(expr)?;
        let status = self
            .state
            .get_mut(self.budget, slot)?
            .expect("owned writeback");
        if path.is_empty() {
            let next = Ownership::moved(self.budget, span)?;
            status.replace_ownership(self.budget, next)?;
            path.finish(self.budget)?;
            return Ok(true);
        }
        if let Ownership::Live { moved } = &mut status.ownership {
            moved.insert(self.budget, path, span)?;
            return Ok(true);
        }
        path.finish(self.budget)?;
        Ok(false)
    }

    fn owned_writeback_place(&self, expr: ExprId) -> Result<Option<(u32, Path)>> {
        let Some((root, path)) = self.place(expr)? else {
            return Ok(None);
        };
        if let PlaceRoot::Local(slot) = root
            && self.state.get(self.budget, slot)?.is_some_and(|status| {
                !matches!(status.ownership, Ownership::Borrowed | Ownership::Read)
            })
        {
            return Ok(Some((slot, path)));
        }
        path.finish(self.budget)?;
        Ok(None)
    }
}
