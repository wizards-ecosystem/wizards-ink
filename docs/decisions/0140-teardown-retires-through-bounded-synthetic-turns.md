# ADR-0140: Teardown retires through bounded synthetic turns

- Status: accepted
- Amended by: [ADR-0209](0209-observable-cleanup-is-lexical.md) (a value that reaches a channel is drained where it is released, so `unbudgeted_drained` can be nonzero in a program that uses channels; while a channel is live, a release that leaves more than 1024 values walks the rest outside the per-turn bound to find those values, as ADR-0209's note of 2026-11-21 says), and by the note of 2026-12-22 at the end (the per-turn bound is the VM's)
- Extended by: [ADR-0146](0146-a-literal-string-is-rooted-for-the-life-of-the-process.md)
  (a rooted literal node is owned by the process root, so machine teardown has nothing of it to retire),
  and by [ADR-0206](0206-a-graph-domain-is-a-tagged-value-whose-handles-are-checked-positions.md) (a domain's slots drain by cursor under the per-turn bound)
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

## Program

> **Added 2026-09-27.** This record was accepted without the template's Program,
> Interactions, Migration status, Rationale and Revisit if sections, and with its rejected
> alternatives under another heading. The sections marked with this date complete it; they
> change nothing this record decides.
>
> - [`teardown_retires_wide_and_deep_structures_through_bounded_turns-01.wzi`](https://github.com/wizards-ecosystem/wizards-ink/blob/1ccfc9136/crates/wizc/tests/fixtures/embedded/programs/memory/teardown_retires_wide_and_deep_structures_through_bounded_turns-01.wzi)
>   builds 2,000-deep chains in a spawned task and shares their list copy-on-write while a
>   sibling runs: the deep and copy-on-write shape the Acceptance names as the stress case.
> - [`teardown_retires_the_machines_own_values_through_bounded_turns-01.wzi`](https://github.com/wizards-ecosystem/wizards-ink/blob/1ccfc9136/crates/wizc/tests/fixtures/embedded/programs/memory/teardown_retires_the_machines_own_values_through_bounded_turns-01.wzi)
>   holds a 1,200-element module-level list, a value the machine itself still owns when the
>   scheduler is gone.
> - [`a_panicking_program_retires_its_survivors_through_bounded_turns-01.wzi`](https://github.com/wizards-ecosystem/wizards-ink/blob/1ccfc9136/crates/wizc/tests/fixtures/embedded/programs/memory/a_panicking_program_retires_its_survivors_through_bounded_turns-01.wzi)
>   panics with a 2,000-deep local and the same module-level list alive, the abnormal exit of
>   the same path.
>
> Each runs on the VM in the test of the same name in
> [`crates/wizc/tests/memory.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wizc/tests/memory.rs).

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
> [`crates/wizc/tests/memory.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wizc/tests/memory.rs)). And a counter is needed: the unbudgeted drain still
> exists for values disposed of with no heap task, which is every value the reference
> interpreter drops and any value dropped outside a machine, so `unbudgeted_drained` is
> reinstated to count it, and staying zero across a VM run is how the bound on VM paths is
> observed rather than asserted. The bound's unit is retired heap nodes per turn: a node's
> own payload, such as a list's scalar elements, is freed with it in that turn, so the
> work of one turn is proportional to the payload of at most `DEFERRED_DROP_BUDGET` nodes,
> and the total time to tear down a heap is proportional to its size. What the record
> bounds is the work between two turns, not the total.

## Rejected

> **Heading, 2026-09-27.** This section was titled "Alternatives refused" when accepted and
> now carries the template's name. Its content is unchanged.

- **Keep the unbounded teardown drain.** Refused: it makes the per-turn bound a property
  of execution rather than of the runtime, and it is unbounded exactly where the heap is
  largest.
- **Truncate teardown at a budget and drop the rest.** Refused: it trades a pause for a
  leak and contradicts ADR-0025. Cleanup that does not run is not cleanup.
- **Run the real scheduler for teardown.** Refused: guest code must not run after the
  program is over, and a synthetic turn is retirement, not scheduling.

## Interactions

> **Added 2026-09-27.**
>
> - **Memory:** extends ADR-0018's budgeted deferred queue to teardown, with the same drain
>   and the same bound. The bound covers VM paths only: values the reference interpreter
>   drops, and values dropped outside a machine, have no heap task and take the counted
>   unbudgeted drain (the 2026-09-07 correction above).
>   [ADR-0146](0146-a-literal-string-is-rooted-for-the-life-of-the-process.md) scopes "may
>   not leak" to what a machine owns: a rooted literal belongs to the process, so teardown
>   has nothing of it to retire. The owned graph domain of
>   [ADR-0131](0131-identity-lives-in-an-owned-graph-domain.md) keeps this bound when it
>   reclaims a domain's payloads ([memory design](../design/memory.md)); graph domains are
>   accepted and unbuilt.
> - **Effects:** none.
> - **Authority:** none.
> - **Concurrency:** the orphaned queue is shared by every machine on a thread, so a machine
>   that leaves while another still has tasks retires nothing and the last one takes the
>   turns (`orphaned_deferred_remains` and
>   `a_departing_machine_leaves_orphans_to_whoever_is_still_running` in
>   [`heap.rs`](../../crates/wizexec/src/interp/heap.rs)). A synthetic turn schedules nothing.
>   The [concurrency design](../design/concurrency.md) keeps teardown's bounded cost distinct
>   from scheduling determinism.
> - **Tooling:** no diagnostic or command changes. The memory gate records
>   `unbudgeted_drained` and `max_deferred_batch` per workload; its 2026-09-23 run in
>   [RESULTS.md](../../benchmarks/memory/RESULTS.md) shows `unbudgeted_drained` falling to 0
>   in `alloc_churn`, `green_fanout` and `deep_drop` because of this record, and every counter
>   set in [gate-2026-09-27.json](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/benchmarks/memory/gate-2026-09-27.json) has it at 0.
> - **Native and component boundaries:** native code runs inside the same machine, so its
>   teardown is this one. A task parked at a yield keeps its native state resident on its
>   frame ([ADR-0107](0107-native-optimization-follows-pointwise-proofs-and-ownership.md),
>   note of 2026-09-27), and that state is released when the machine drops:
>   `tearing_down_a_vm_with_a_resident_task_releases_its_state` in
>   `memory.rs` drops a machine from a host panic while a
>   child is resident, with and without direct calls in flight, and finds nothing live or
>   deferred and the next run unaffected
>   ([native cost record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/native-cost-2026-09-27.md)). Nothing is deferred in
>   that test's programs, so it holds the per-turn bound only trivially;
>   `tearing_down_a_vm_with_a_resident_task_retires_its_deep_value_through_bounded_turns`
>   observes it: a resident child's 2,000-deep chain retires through synthetic turns with no
>   batch above 256 and `unbudgeted_drained` at 0, and the test fails when teardown drains
>   without the budget; the measured turn count and the budget-bypassed control are the test's
>   row in the [native cost record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/native-cost-2026-09-27.md) (note of 2026-10-01).
>   The portable format is unchanged.
> - **Self-hosting:** none.

## Migration status

> **Added 2026-09-27.** This landed in greenfield incubation, before the Foundation Baseline
> of [ADR-0126](0126-stability-is-earned-in-stages.md). No program's meaning, output or
> portable artifact changed, and no pinned project exists, so there is no migration step.

## Acceptance

After VM destruction the deferred queue is empty, `unbudgeted_drained` is zero,
`max_deferred_batch` is at or below the configured per-turn bound, cleanup order is
unchanged, a cleanup failure cannot skip later cleanup, and cancellation or termination
still retires every value. Deep and wide copy-on-write structures that survive to
shutdown are the stress case.

> **Correction, 2026-09-07:** the change that accepted this record removed
> `unbudgeted_drained`, so for one day the acceptance named a counter that did not exist.
> The counter is reinstated with the meaning above, values retired with no heap task to
> defer to, and every VM case in [`crates/wizc/tests/memory.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wizc/tests/memory.rs) asserts it is zero after
> destruction, beside `deferred` at zero and `max_deferred_batch` at or under the bound.
> Values the machine holds at teardown, and the abnormal exit of a panicking program, are
> now cases of their own.

## Rationale

> **Added 2026-09-27.** A per-turn bound that one path escapes bounds execution, not the
> runtime, and the path it escaped was the one where the heap is largest. Keeping the
> unbounded drain leaves that hole; truncating closes it with a leak that ADR-0025 forbids;
> running the real scheduler would run guest code after the program is over. A synthetic
> turn reuses the drain and the bound every scheduler turn already has, so teardown adds no
> second retirement mechanism, and `unbudgeted_drained` staying 0 after destruction is how
> the bound on VM paths is observed rather than asserted.

## Revisit if

> **Added 2026-09-27.**
>
> - A real program's teardown keeps the per-turn bound yet takes long enough in total that a
>   host needs to stop it early, which this record's full cleanup forbids.
> - A runtime target arrives where synthetic turns cannot run after the scheduler is gone.
> - Graph domains ([ADR-0131](0131-identity-lives-in-an-owned-graph-domain.md)) are built and
>   a domain's payloads cannot be reclaimed in per-turn batches of retired nodes.

**Amended 2026-12-22.** The per-turn bound is the VM's. Native code has no deferred queue: its drain
([`object.rs`](../../crates/wizexec/src/compiled/object.rs)) frees a value of any size in one step, so
native teardown is not the VM's, against what Interactions says. This is accepted: the operating system
preempts native code, so the machine does not stall, and the program's other tasks wait for that one
drop.
