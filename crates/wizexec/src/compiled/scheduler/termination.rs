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
                        suppress(&mut self.primary, cleanup);
                    }
                } else {
                    suppress(&mut self.primary, failure);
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
            suppress(&mut exit.primary, failure);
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
    for index in 0..causes.len() {
        if same_termination(primary, &causes[index]) {
            return Some(causes.remove(index));
        }
        if let Some(request) = take_termination(primary, &mut causes[index].suppressed) {
            return Some(request);
        }
    }
    None
}

fn suppress(primary: &mut Failure, mut failure: Failure) {
    if carries_deadlock(primary) {
        drop_nested_deadlock(&mut failure);
        if matches!(failure.cause, Cause::Deadlock) {
            primary.suppressed.append(&mut failure.suppressed);
            return;
        }
    }
    primary.suppressed.push(failure);
}

fn carries_deadlock(failure: &Failure) -> bool {
    matches!(failure.cause, Cause::Deadlock) || failure.suppressed.iter().any(carries_deadlock)
}

fn drop_nested_deadlock(failure: &mut Failure) {
    let mut retained = Vec::new();
    for mut nested in std::mem::take(&mut failure.suppressed) {
        drop_nested_deadlock(&mut nested);
        if matches!(nested.cause, Cause::Deadlock) {
            retained.append(&mut nested.suppressed);
        } else {
            retained.push(nested);
        }
    }
    failure.suppressed = retained;
}
