use super::*;

#[cfg(test)]
mod tests;

type Query = (usize, Reg);

struct ScalarFrame {
    query: Query,
    definitions: std::vec::IntoIter<(usize, Op)>,
    found: Option<ScalarKind>,
}

enum ScalarStep {
    Enter(Query),
    Definitions(ScalarFrame),
    Merge(ScalarFrame),
}

pub(super) fn scalar_kind_at(body: &Body, before: usize, reg: Reg) -> Option<ScalarKind> {
    #[cfg(feature = "stack-profile")]
    crate::stack_profile::sample("native.proof.scalar");
    let mut visiting = HashSet::new();
    let mut pending = vec![ScalarStep::Enter((before, reg))];
    let mut result = None;
    while let Some(step) = pending.pop() {
        match step {
            ScalarStep::Enter(query @ (before, reg)) => {
                let shape_changes = body.code.iter().copied().any(|op| {
                    matches!(op, Op::VariantRef(dst, _, _) | Op::TakeProject(dst, _, _)
                        | Op::Call(dst, _, _, _, _) if dst == reg)
                });
                if !shape_changes && let Some(kind) = body.scalar_types[reg as usize] {
                    result = Some(kind.into());
                    continue;
                }
                if !visiting.insert(query) {
                    return None;
                }
                let definitions = reaching_assignments(body, before, reg).into_iter();
                let found = if entry_reaches_without_assignment(body, before, reg) {
                    if reg >= body.params {
                        return None;
                    }
                    Some(body.scalar_types[reg as usize]?.into())
                } else {
                    None
                };
                pending.push(ScalarStep::Definitions(ScalarFrame {
                    query,
                    definitions,
                    found,
                }));
            }
            ScalarStep::Definitions(mut frame) => {
                let Some((at, op)) = frame.definitions.next() else {
                    visiting.remove(&frame.query);
                    result = frame.found;
                    continue;
                };
                pending.push(ScalarStep::Merge(frame));
                result = if let Some(kind) = body.scalar_results[at] {
                    Some(kind.into())
                } else {
                    match op {
                        Op::Int(..)
                        | Op::AddInt(..)
                        | Op::SubInt(..)
                        | Op::MulInt(..)
                        | Op::DivInt(..)
                        | Op::RemInt(..)
                        | Op::AddIntImm(..)
                        | Op::SubIntImm(..)
                        | Op::MulIntImm(..)
                        | Op::DivIntImm(..)
                        | Op::RemIntImm(..)
                        | Op::NegInt(..)
                        | Op::IncrementInt(..)
                        | Op::IterLen(..) => Some(ScalarKind::Int),
                        Op::Float(..)
                        | Op::AddFloat(..)
                        | Op::SubFloat(..)
                        | Op::MulFloat(..)
                        | Op::DivFloat(..)
                        | Op::RemFloat(..)
                        | Op::NegFloat(..) => Some(ScalarKind::Float),
                        Op::Bool(..)
                        | Op::Not(..)
                        | Op::Eq(..)
                        | Op::Ne(..)
                        | Op::Lt(..)
                        | Op::Le(..)
                        | Op::Gt(..)
                        | Op::Ge(..)
                        | Op::IsVariant(..) => Some(ScalarKind::Bool),
                        Op::Unit(..) => Some(ScalarKind::Unit),
                        Op::Dup(_, src)
                        | Op::Move(_, src)
                        | Op::Load(_, Root::Local(src))
                        | Op::Borrow(_, Root::Local(src))
                        | Op::TakeLoad(_, Root::Local(src))
                        | Op::Store(Root::Local(_), src)
                        | Op::TakeStore(Root::Local(_), src) => {
                            pending.push(ScalarStep::Enter((at, src)));
                            None
                        }
                        _ => return None,
                    }
                };
            }
            ScalarStep::Merge(mut frame) => {
                let kind = result?;
                if frame.found.is_some_and(|existing| existing != kind) {
                    return None;
                }
                frame.found = Some(kind);
                pending.push(ScalarStep::Definitions(frame));
            }
        }
    }
    result
}

enum NonnegativeStep {
    Enter(Query),
    Definition(usize, Op),
    Leave(Query),
}

pub(super) fn nonnegative_at(body: &Body, before: usize, reg: Reg) -> bool {
    #[cfg(feature = "stack-profile")]
    crate::stack_profile::sample("native.proof.nonnegative");
    let mut visiting = HashSet::new();
    let mut pending = vec![NonnegativeStep::Enter((before, reg))];
    while let Some(step) = pending.pop() {
        match step {
            NonnegativeStep::Enter(query @ (before, reg)) => {
                if entry_reaches_without_assignment(body, before, reg) {
                    return false;
                }
                if !visiting.insert(query) {
                    continue;
                }
                let definitions = reaching_assignments(body, before, reg);
                if definitions.is_empty() {
                    return false;
                }
                pending.push(NonnegativeStep::Leave(query));
                pending.extend(
                    definitions
                        .into_iter()
                        .rev()
                        .map(|(at, op)| NonnegativeStep::Definition(at, op)),
                );
            }
            NonnegativeStep::Definition(at, op) => match op {
                Op::Int(_, value) if value >= 0 => {}
                Op::Dup(_, src)
                | Op::Move(_, src)
                | Op::Load(_, Root::Local(src))
                | Op::Borrow(_, Root::Local(src))
                | Op::TakeLoad(_, Root::Local(src))
                | Op::Store(Root::Local(_), src)
                | Op::TakeStore(Root::Local(_), src)
                | Op::IncrementInt(src, _) => pending.push(NonnegativeStep::Enter((at, src))),
                Op::AddInt(_, a, b) | Op::MulInt(_, a, b) => {
                    pending.push(NonnegativeStep::Enter((at, b)));
                    pending.push(NonnegativeStep::Enter((at, a)));
                }
                Op::AddIntImm(_, src, value) | Op::MulIntImm(_, src, value) if value >= 0 => {
                    pending.push(NonnegativeStep::Enter((at, src)))
                }
                Op::SubIntImm(_, src, value) if value <= 0 => {
                    pending.push(NonnegativeStep::Enter((at, src)))
                }
                Op::RemIntImm(_, src, divisor) if divisor > 0 => {
                    pending.push(NonnegativeStep::Enter((at, src)))
                }
                _ => return false,
            },
            NonnegativeStep::Leave(query) => {
                visiting.remove(&query);
            }
        }
    }
    true
}

struct BoundFrame {
    query: Query,
    definitions: std::vec::IntoIter<(usize, Op)>,
    found: Option<u64>,
}

enum BoundStep {
    Enter(Query),
    Definitions(BoundFrame),
    Merge(BoundFrame),
    Add(u64),
    Mul(u64),
}

pub(super) fn nonnegative_remainder_bound(body: &Body, before: usize, reg: Reg) -> Option<u64> {
    #[cfg(feature = "stack-profile")]
    crate::stack_profile::sample("native.proof.remainder");
    let mut visiting = HashSet::new();
    let mut pending = vec![BoundStep::Enter((before, reg))];
    let mut result = None;
    while let Some(step) = pending.pop() {
        match step {
            BoundStep::Enter(query @ (before, reg)) => {
                if visiting.contains(&query) || entry_reaches_without_assignment(body, before, reg)
                {
                    return None;
                }
                visiting.insert(query);
                pending.push(BoundStep::Definitions(BoundFrame {
                    query,
                    definitions: reaching_assignments(body, before, reg).into_iter(),
                    found: None,
                }));
            }
            BoundStep::Definitions(mut frame) => {
                let Some((at, op)) = frame.definitions.next() else {
                    visiting.remove(&frame.query);
                    result = frame.found;
                    continue;
                };
                pending.push(BoundStep::Merge(frame));
                match op {
                    Op::Int(_, value) if value >= 0 => result = Some(value as u64),
                    Op::RemIntImm(_, src, divisor)
                        if divisor > 0 && nonnegative_at(body, at, src) =>
                    {
                        result = Some(divisor as u64 - 1)
                    }
                    Op::AddIntImm(_, src, immediate) if immediate >= 0 => {
                        pending.push(BoundStep::Add(immediate as u64));
                        pending.push(BoundStep::Enter((at, src)));
                    }
                    Op::MulIntImm(_, src, immediate) if immediate >= 0 => {
                        pending.push(BoundStep::Mul(immediate as u64));
                        pending.push(BoundStep::Enter((at, src)));
                    }
                    Op::Dup(_, src)
                    | Op::Move(_, src)
                    | Op::Load(_, Root::Local(src))
                    | Op::Borrow(_, Root::Local(src))
                    | Op::TakeLoad(_, Root::Local(src))
                    | Op::Store(Root::Local(_), src)
                    | Op::TakeStore(Root::Local(_), src) => {
                        pending.push(BoundStep::Enter((at, src)))
                    }
                    _ => return None,
                }
            }
            BoundStep::Merge(mut frame) => {
                let bound = result?;
                frame.found = Some(frame.found.map_or(bound, |current| current.max(bound)));
                pending.push(BoundStep::Definitions(frame));
            }
            BoundStep::Add(immediate) => {
                result = result
                    .and_then(|bound| bound.checked_add(immediate))
                    .filter(|bound| *bound <= i64::MAX as u64)
            }
            BoundStep::Mul(immediate) => {
                result = result
                    .and_then(|bound| bound.checked_mul(immediate))
                    .filter(|bound| *bound <= i64::MAX as u64)
            }
        }
    }
    result
}

pub(super) fn borrowed_list_origin(
    body: &Body,
    mut before: usize,
    mut reg: Reg,
) -> Option<(usize, Reg)> {
    #[cfg(feature = "stack-profile")]
    crate::stack_profile::sample("native.proof.borrowed-list");
    let mut visiting = HashSet::new();
    loop {
        if !visiting.insert((before, reg)) {
            return None;
        }
        let (at, op) = unique_reaching_assignment(body, before, reg)?;
        match op {
            Op::Borrow(_, Root::Local(owner)) => return Some((at, owner)),
            Op::Dup(_, src) | Op::Move(_, src) => {
                before = at;
                reg = src;
            }
            _ => return None,
        }
    }
}
