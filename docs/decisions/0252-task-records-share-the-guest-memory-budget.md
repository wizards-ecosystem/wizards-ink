# ADR-0252: Task records share the guest memory budget

- Status: accepted
- Date: 2026-12-28
- Amends: [ADR-0228](0228-every-register-has-a-type-at-every-instruction.md) item 7 and [chapter 7](../spec/07-errors.md#guest-memory-budget)

## Problem

A chain of spawned tasks can retain a copy of every caller's trace at each depth. At a 64 MiB guest limit, a retained run used about 3 GiB of host memory in two seconds before the host refused an allocation. The guest budget covered handles and frames but excluded the records that made this growth possible. A child whose first frame was refused with a resource capture also panicked while trying to close it because its unstarted frame had no register for the close argument.

## Program

[The task memory check](../../crates/wizc/tests/determinism.rs) runs a chain of children that each pass a resource to the next. [The transferable task program](../../crates/wizc/tests/programs/concurrency/a_transfer_bound_lets_a_generic_function_cross_tasks.wzi) exercises task admission through the normal language path.

## Decision

The shared guest memory account charges each admitted child for its scheduler task record and inherited call trace. The VM reserves space for a possible private copy of its call trace, and native code reserves space for the child's recorded caller sites. Each spawn also reserves a retained entry in its parent's scope ledger. A task releases its record charge when it retires; a scope entry releases its charge when the ledger removes it or the scope ends. A failed reservation refuses the spawn with `guest-memory` before the child becomes runnable. An unstarted frame uses a separate cleanup register, even when it has no parameters, so a refused child closes its resource captures.

## Rejected

- A fixed maximum number of tasks would reject programs independently of their chosen memory budget and miss the cost of deep traces.
- Charging only task handles and guest frames leaves scheduler records able to exhaust host memory first.
- Raising the default memory limit makes the uncounted growth larger.

## Interactions

Both engines use the same guest memory account and report the attempted live total. Their different task representations give different byte counts. The charge covers task state, the inherited trace, live child ledger slots, and retained results, with capacity allowance for ledger storage. Fixed scope headers, compiler data and component allocations remain outside the guest account. Cancellation and failed admission release the charges they acquired.

## Migration status

Before the Foundation Baseline, a program near its declared memory limit can receive `guest-memory` at a spawn that previously ran. Source syntax, image layout and authority do not change.

## Acceptance

The task chain ends with a guest memory resource-limit report on VM and native at a 100,000-byte limit. A child refused at its first frame closes its resource capture without a runtime panic. The ordinary task corpus still passes.

## Rationale

The task record and call trace exist only because the guest spawned a child. Charging them at admission makes a memory limit bound this retained state without introducing a separate task quota. The scope charge remains while its result is retained, including after the child itself retires.

## Revisit if

The scheduler stops copying inherited traces or a measured layout supplies a smaller safe reservation without losing the bound.
