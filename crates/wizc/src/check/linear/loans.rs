use crate::ast::{ExprId, ExprKind};
use crate::span::Span;

use super::storage::Result;
use super::{PlaceRoot, Walk, storage};

impl Walk<'_> {
    pub(super) fn check_comparison_path(
        &mut self,
        slot: u32,
        path: &[u32],
        span: Span,
    ) -> Result<()> {
        for index in 0..self.comparison_loans.len() {
            self.budget.work(1)?;
            let loan = self.comparison_loans[index];
            if self.linear_ty(loan)?.is_none() {
                continue;
            }
            if self.loan_overlaps(loan, slot, path)? {
                return self.report(
                    "resource-borrow-conflict",
                    span,
                    "this place is borrowed by the left operand until its comparison finishes",
                );
            }
        }
        self.check_read_loans(0, slot, path, span)
    }

    /// A `read` argument stays borrowed until its call returns.
    pub(super) fn check_read_loans(
        &mut self,
        from: usize,
        slot: u32,
        path: &[u32],
        span: Span,
    ) -> Result<()> {
        for index in from..self.read_loans.len() {
            self.budget.work(1)?;
            if self.loan_overlaps(self.read_loans[index], slot, path)? {
                return self.report(
                    "resource-borrow-conflict",
                    span,
                    "this place is read by an argument until its call returns",
                );
            }
        }
        Ok(())
    }

    /// Whether a `read` argument is a linear place, which the call borrows where it stands.
    pub(super) fn is_read_loan(&mut self, expr: ExprId) -> Result<bool> {
        Ok(match self.linear_place(expr)? {
            Some((_, path)) => {
                path.finish(self.budget)?;
                true
            }
            None => false,
        })
    }

    pub(super) fn check_comparison_mutation(&mut self, mut expr: ExprId) -> Result<()> {
        let span = self.expr_span(expr)?;
        loop {
            if let Some((root, path)) = self.place(expr)? {
                let result = match root {
                    PlaceRoot::Local(slot) => {
                        self.check_comparison_path(slot, path.as_slice(), span)
                    }
                    PlaceRoot::Capture => Ok(()),
                };
                return path.finish(self.budget).and(result);
            }
            match self.expr_kind(expr)? {
                ExprKind::Index { base, .. } | ExprKind::Field { base, .. } => expr = *base,
                _ => return Ok(()),
            }
        }
    }

    /// How many read loans this call holds: its own linear `read` places.
    pub(super) fn call_read_loans(&mut self, call: ExprId) -> Result<usize> {
        let (receiver, args) = match self.expr_kind(call)? {
            ExprKind::Call { args, .. } => (None, args),
            ExprKind::MethodCall { base, args, .. } => (Some(*base), args),
            _ => return Ok(0),
        };
        let mut count = 0;
        if let Some(base) = receiver
            && self.receiver_reads(call)?
            && self.is_read_loan(base)?
        {
            count += 1;
        }
        for (index, arg) in args.iter().enumerate() {
            self.budget.work(1)?;
            if self.argument_reads(call, index)? && self.is_read_loan(arg.value)? {
                count += 1;
            }
        }
        Ok(count)
    }

    fn loan_overlaps(&self, loan: ExprId, slot: u32, path: &[u32]) -> Result<bool> {
        let Some((root, borrowed)) = self.place(loan)? else {
            return Ok(false);
        };
        let overlaps = matches!(root, PlaceRoot::Local(owner) if owner == slot)
            && storage::paths_overlap(self.budget, path, borrowed.as_slice())?;
        borrowed.finish(self.budget)?;
        Ok(overlaps)
    }
}
