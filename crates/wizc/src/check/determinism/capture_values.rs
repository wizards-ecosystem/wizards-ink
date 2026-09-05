use super::*;

enum CloneStep<'a> {
    Value(&'a CallableValue),
    Target(&'a Callable),
    FinishValue {
        start: usize,
        unknown: bool,
    },
    FinishClosure {
        start: usize,
        module: ModuleId,
        expr: ExprId,
        captures: &'a [ChannelValue],
    },
}

impl Clone for CallableValue {
    fn clone(&self) -> Self {
        let mut pending = vec![CloneStep::Value(self)];
        let mut values = Vec::new();
        let mut targets = Vec::new();
        while let Some(step) = pending.pop() {
            match step {
                CloneStep::Value(value) => {
                    pending.push(CloneStep::FinishValue {
                        start: targets.len(),
                        unknown: value.unknown,
                    });
                    pending.extend(value.targets.iter().rev().map(CloneStep::Target));
                }
                CloneStep::Target(Callable::Named(id)) => targets.push(Callable::Named(*id)),
                CloneStep::Target(Callable::Builtin(id)) => targets.push(Callable::Builtin(*id)),
                CloneStep::Target(Callable::Closure {
                    module,
                    expr,
                    captures,
                    capture_callables,
                }) => {
                    pending.push(CloneStep::FinishClosure {
                        start: values.len(),
                        module: *module,
                        expr: *expr,
                        captures,
                    });
                    pending.extend(capture_callables.iter().rev().map(CloneStep::Value));
                }
                CloneStep::FinishValue { start, unknown } => values.push(CallableValue {
                    targets: targets.split_off(start),
                    unknown,
                }),
                CloneStep::FinishClosure {
                    start,
                    module,
                    expr,
                    captures,
                } => targets.push(Callable::Closure {
                    module,
                    expr,
                    captures: captures.to_vec(),
                    capture_callables: values.split_off(start),
                }),
            }
        }
        values.pop().expect("one cloned callable value")
    }
}

impl Drop for CallableValue {
    fn drop(&mut self) {
        let mut pending = std::mem::take(&mut self.targets);
        while let Some(target) = pending.pop() {
            if let Callable::Closure {
                capture_callables, ..
            } = target
            {
                for mut value in capture_callables {
                    pending.append(&mut value.targets);
                }
            }
        }
    }
}
