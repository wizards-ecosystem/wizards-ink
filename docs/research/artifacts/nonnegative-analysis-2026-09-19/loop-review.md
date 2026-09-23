# Wizzy: nonnegative values in loops

## The question

Does this traversal check enough to justify closing a cyclic sign dependency
when different branches feed values back into each other? What would you
change before extending it?

`nonnegative_at(body, pc, r)` should return `true` only if `r >= 0` whenever
execution reaches `pc` without an earlier trap. A `false` result means
“not proved.” Integers are signed 64-bit values. Registers can be reassigned;
the bytecode is not SSA.

Wizzy works backward through reaching assignments, checking both sides of
branches without using their predicates. An unassigned entry path fails the
proof. Revisiting an active `(pc, register)` pair stops that expansion, but the
remaining definitions still have to pass. The pair leaves the active set when
its expansion finishes; it is not cached as proved.

The result lets native lowering replace `x % 8` with `x & 7`. A wrong sign fact
would turn `-1 % 8` from -1 into 7. It also removes the negative-input correction
in power-of-two division and feeds remainder bounds used by some list and
overflow checks.

## Example

This hand-built bytecode runs two iterations, alternating branches. `r0` is an
incoming Boolean, `r1` is x, and `r2` is y. Both additions are checked.

```text
 0  Int(1, 0)                 // x = 0
 1  Int(2, 1)                 // y = 1
 2  Int(4, 0)                 // count = 0
 3  Int(5, 2)                 // limit = 2
 4  JumpIfIntGe(4, 5, 13)
 5  JumpIfFalse(0, 8)
 6  Dup(1, 2)                 // x = y
 7  Jump(9)
 8  AddIntImm(2, 1, 1)        // y = x + 1
 9  RemIntImm(3, 1, 8)        // query: nonnegative_at(body, 9, 1)
10  Not(0, 0)
11  AddIntImm(4, 4, 1)
12  Jump(4)
13  Return(3)
```

The query accepts. Its dependencies include the cycle
`(9, r1) → (6, r2) → (8, r1) → (6, r2)`.

Replacing instruction 8 with `Int(2, -1)` makes it reject. With `r0 = false`,
x then becomes -1 on the second iteration. Making y an unknown incoming
parameter and skipping its initialization also makes it reject.

These query results were checked in a reduced Python model, not by running
Wizzy.

## Other assumptions

Native `IncrementInt` lowering omits the overflow check. It relies on
exclusive-range lowering to preserve `index < limit <= Int.MAX` at the step;
nonnegativity alone is not enough. The example uses checked additions instead.

`Op::assigned_reg()` reports one destination, not additional caller-local writes
from call writebacks. Whether surrounding compiler rules prevent stale sign
facts across those writes remains unverified.

## Analysis

```rust
type Query = (usize, Reg);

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
```

## Control-flow helpers

```rust
fn op_successors(body: &Body, pc: usize) -> Vec<usize> {
    match body.code[pc] {
        Op::Jump(target) | Op::IncrementInt(_, target) => vec![target as usize],
        Op::JumpIfFalse(_, target) | Op::JumpIfTrue(_, target) | Op::JumpIfIntGe(_, _, target) => {
            vec![pc + 1, target as usize]
        }
        Op::Return(_) | Op::Panic(_) => Vec::new(),
        _ => vec![pc + 1],
    }
}

fn assigned_reg(op: Op) -> Option<Reg> {
    op.assigned_reg()
}

fn reaches_without_assignment(body: &Body, from: usize, target: usize, reg: Reg) -> bool {
    let mut seen = vec![false; body.code.len()];
    let mut work = vec![from];
    while let Some(pc) = work.pop() {
        if pc == target {
            return true;
        }
        if pc >= body.code.len() || std::mem::replace(&mut seen[pc], true) {
            continue;
        }
        if assigned_reg(body.code[pc]) == Some(reg) {
            continue;
        }
        work.extend(op_successors(body, pc));
    }
    false
}

fn entry_reaches_without_assignment(body: &Body, before: usize, reg: Reg) -> bool {
    reaches_without_assignment(body, 0, before, reg)
}

fn reaching_assignments(body: &Body, before: usize, reg: Reg) -> Vec<(usize, Op)> {
    body.code
        .iter()
        .copied()
        .enumerate()
        .filter(|(at, op)| {
            assigned_reg(*op) == Some(reg)
                && op_successors(body, *at)
                    .into_iter()
                    .any(|successor| reaches_without_assignment(body, successor, before, reg))
        })
        .collect()
}
```

`Reg` is `u32`. `Root::Local(r)` names a binding slot in the same frame.
For this example, `Int`, `Dup`, `AddIntImm`, `RemIntImm`, and `Not` report their
first register as the destination; jumps and `Return` report no assignment.
In the full instruction set, ordinary result-producing instructions report
their result register, and local `Store`/`TakeStore` report the local destination.
