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

pub(super) fn scalar_kind_at(
    body: &Body,
    program: &Program,
    before: usize,
    reg: Reg,
) -> Option<ScalarKind> {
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
                let definitions = reaching_writes(body, program, before, reg).into_iter();
                let found = if entry_reaches_without_write(body, program, before, reg) {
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
                if op.assigned_reg() != Some(frame.query.1) {
                    return None;
                }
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

pub(super) fn borrowed_list_origin(
    body: &Body,
    program: &Program,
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
        let (at, op) = unique_reaching_assignment(body, program, before, reg)?;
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
