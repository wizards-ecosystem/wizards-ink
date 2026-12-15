use crate::execution::TaskKey;

use super::super::failure::{Cause, Failure};

pub(super) struct Termination {
    primary: Failure,
    initiator: Option<TaskKey>,
    suppressed: Vec<Failure>,
}

impl Termination {
    pub(super) fn new(primary: Failure, initiator: Option<TaskKey>) -> Self {
        debug_assert!(matches!(primary.cause, Cause::Termination(_)));
        Self {
            primary,
            initiator,
            suppressed: Vec::new(),
        }
    }

    pub(super) fn initiated_by(&self, key: TaskKey) -> bool {
        self.initiator == Some(key)
    }

    pub(super) fn retire(&mut self, key: TaskKey, mut failure: Failure) {
        if self.initiated_by(key) {
            if same_termination(&self.primary, &failure) {
                self.primary = failure;
            } else {
                if let Some(request) = take_termination(&self.primary, &mut failure.suppressed) {
                    self.primary = request;
                }
                if matches!(failure.cause, Cause::Interrupted) {
                    for cleanup in failure.suppressed {
                        self.primary.suppress(cleanup);
                    }
                } else {
                    self.primary.suppress(failure);
                }
            }
            self.initiator = None;
        } else if matches!(failure.cause, Cause::Interrupted) {
            self.suppressed.extend(failure.suppressed);
        } else {
            self.suppressed.push(failure);
        }
    }

    pub(super) fn root_outcome(
        exit: Option<Self>,
        outcome: Result<(), Failure>,
    ) -> Result<(), Failure> {
        let Some(mut exit) = exit else {
            return outcome;
        };
        if let Err(failure) = outcome {
            exit.retire(TaskKey::ROOT, failure);
        }
        for failure in exit.suppressed {
            exit.primary.suppress(failure);
        }
        Err(exit.primary)
    }
}

fn same_termination(left: &Failure, right: &Failure) -> bool {
    match (&left.cause, &right.cause) {
        (Cause::Termination(left_code), Cause::Termination(right_code)) => {
            left_code == right_code && left.trace.first() == right.trace.first()
        }
        _ => false,
    }
}

fn take_termination(primary: &Failure, causes: &mut Vec<Failure>) -> Option<Failure> {
    let mut pending = vec![causes];
    while let Some(siblings) = pending.pop() {
        if let Some(index) = siblings
            .iter()
            .position(|failure| same_termination(primary, failure))
        {
            return Some(siblings.remove(index));
        }
        pending.extend(
            siblings
                .iter_mut()
                .rev()
                .map(|failure| &mut failure.suppressed),
        );
    }
    None
}
