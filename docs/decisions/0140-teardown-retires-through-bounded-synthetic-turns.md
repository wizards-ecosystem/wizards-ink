# ADR-0140: Teardown retires through bounded synthetic turns

- Status: accepted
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
