# ADR-0140: Teardown retires through bounded synthetic turns

- Status: accepted
- Extended by: [ADR-0146](0146-a-literal-string-is-rooted-for-the-life-of-the-process.md)
  (a rooted literal node is owned by the process root, so machine teardown has nothing of it to retire)
- Date: 2026-09-06
- Authority: the owner accepted the hardening pass that removed the one unbudgeted
  retirement path the runtime still had
- Extends: [ADR-0018](0018-research-pass-refinements.md) (the budgeted deferred-free
  queue), [ADR-0025](0025-resource-cleanup.md) (cleanup runs and runs in reverse), and
  [ADR-0082](0082-linearity-is-structural.md) (one unwind, cleanup admission)

## Problem

Deferred retirement is budgeted per scheduler turn: each turn drains at most
`DEFERRED_DROP_BUDGET` values so a large drop cannot stall the machine. Final VM teardown
had no turn to charge, so it drained whatever was left in one unbounded step. That is the
one path in the runtime whose work is proportional to the size of the surviving heap and
bounded by nothing, and `unbudgeted_drained` in `wizc::memory::runtime_counters` existed
only to count it.

An unbounded step at teardown is not a small exception. It is the shape of pause the
per-turn budget exists to forbid, moved to the one moment nobody measures, and it makes
the bound a statement about execution rather than about the runtime.

## Decision

**Teardown retires through bounded synthetic turns.** When guest tasks are finished and
orphaned deferred retirement remains, the runtime performs synthetic teardown turns until
the queue is empty. Each synthetic turn obeys the same per-turn deferred-drain bound a
scheduler turn obeys, and uses the same retirement mechanism.

Teardown must fully clean up. It may not truncate, leak, or skip. It may not run guest
code: a synthetic turn is retirement only, never scheduling. Reverse cleanup order, the
one-unwind rule and cleanup-failure reporting are unchanged; a failure during one
synthetic turn does not skip the turns after it.

The consequence is that every drain in the runtime is bounded, on every path, and no
counter needs to record an exception.

> **Correction, 2026-09-07:** the paragraph above overstated two things. Values the
> machine itself holds, a module-level value among them, dropped after the synthetic turns
> with no heap task to defer to and took the drain no turn budgets; the machine now runs
> its teardown under a heap task of its own, so they retire through the same turns
> (`teardown_retires_the_machines_own_values_through_bounded_turns` and
> `a_panicking_program_retires_its_survivors_through_bounded_turns` in
> `crates/wizc/tests/memory.rs`). And a counter is needed: the unbudgeted drain still
> exists for values disposed of with no heap task, which is every value the reference
> interpreter drops and any value dropped outside a machine, so `unbudgeted_drained` is
> reinstated to count it, and staying zero across a VM run is how the bound on VM paths is
> observed rather than asserted. The bound's unit is retired heap nodes per turn: a node's
> own payload, such as a list's scalar elements, is freed with it in that turn, so the
> work of one turn is proportional to the payload of at most `DEFERRED_DROP_BUDGET` nodes,
> and the total time to tear down a heap is proportional to its size. What the record
> bounds is the work between two turns, not the total.

## Alternatives refused

- **Keep the unbounded teardown drain.** Refused: it makes the per-turn bound a property
  of execution rather than of the runtime, and it is unbounded exactly where the heap is
  largest.
- **Truncate teardown at a budget and drop the rest.** Refused: it trades a pause for a
  leak and contradicts ADR-0025. Cleanup that does not run is not cleanup.
- **Run the real scheduler for teardown.** Refused: guest code must not run after the
  program is over, and a synthetic turn is retirement, not scheduling.

## Acceptance

After VM destruction the deferred queue is empty, `unbudgeted_drained` is zero,
`max_deferred_batch` is at or below the configured per-turn bound, cleanup order is
unchanged, a cleanup failure cannot skip later cleanup, and cancellation or termination
still retires every value. Deep and wide copy-on-write structures that survive to
shutdown are the stress case.

> **Correction, 2026-09-07:** the change that accepted this record removed
> `unbudgeted_drained`, so for one day the acceptance named a counter that did not exist.
> The counter is reinstated with the meaning above, values retired with no heap task to
> defer to, and every VM case in `crates/wizc/tests/memory.rs` asserts it is zero after
> destruction, beside `deferred` at zero and `max_deferred_batch` at or under the bound.
> Values the machine holds at teardown, and the abnormal exit of a panicking program, are
> now cases of their own.
