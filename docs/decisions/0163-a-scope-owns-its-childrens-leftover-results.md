# ADR-0163: A scope owns its children's leftover results

- Status: accepted; implemented on the VM and the native tier
- Amended by: [ADR-0182](0182-scope-deterministic-leaves-the-language.md) (deterministic scopes no longer charge a result's cleanup; the scope's ownership of leftover results stands, and the fixture named here runs a plain `scope`)
- Date: 2026-10-18
- Amended by: [ADR-0170](0170-a-close-takes-its-argument-apart-and-never-closes-it-again.md)
  (a scope's exit in its frame's cleanup order; the owner's wait moves to the frame that
  opened the scope; a child that still cannot run when its owner finishes unwinding passes
  to the scope above), [ADR-0171](0171-quiet-host-measurements-run-on-the-laptop-runner.md)
  (where the memory gate is measured), [ADR-0176](0176-performance-numbers-are-information-not-doors.md)
  (the revisit clause reads a measurement, not a bound)
- Amends: [ADR-0083](0083-one-runtime-driver.md) in what a scope does at exit,
  [ADR-0132](0132-a-resource-may-move-between-tasks-atomically.md) in who owns a task
  result that no join took, and [ADR-0088](0088-deterministic-scopes-count-owners-by-task.md)
  in which task a deterministic scope charges that result's cleanup to
- Extends: [ADR-0005](0005-colorless-concurrency.md) and
  [ADR-0135](0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md)

## Problem

A task's result that no `join` took was closed by whichever side let go last: the task
itself at return when its handle had already been dropped, or the task dropping the handle
when the child had already finished. Which task ran the close, and therefore the order of
its effects, depended on the schedule. Inside `scope deterministic` that ambiguity could
only be refused, and since `join` is itself a cancellation point, a joined task whose
result's cleanup exercised authority had to be refused too. The refusal was sound and
small, but it stood in for a missing owner: the runtime had no answer to who owns a
child's result between the child finishing and someone taking it.

## Program

The determinism fixture `a_task_result_belongs_to_the_scope_that_started_it` in
[crates/wizc/tests/determinism.rs](../../crates/wizc/tests/determinism.rs): a deterministic
scope spawns a task whose result holds a file handle, once joined and once not, and prints
the same output on the VM and under eight simulation seeds. The ownership fixtures
`an_unjoined_task_result_closes_when_its_scope_exits` and
`a_failing_scope_closes_its_unjoined_results_in_its_own_task` in
[concurrency.rs](../../crates/wizc/tests/concurrency.rs) print the close at scope exit on
the VM and the native tier.

## Decision

**A task's result belongs to the scope that spawned the task.** The scope records every
child's result in spawn order. When the scope exits, on the normal path, through a child's
failure, or through its own panic, cancellation or `exit`, and after its children have
retired, it closes every result that no `join` took, in its own task, in spawn order,
before its next instruction. A `join` takes a linear result exactly once. A task handle
must not outlive its scope: a handle that is the value of its scope, that is assigned,
lent or pushed into a binding declared outside the scope, that is returned or propagated
by `try`, or that a closure captures and lets out the same way is refused with
`task-escapes-scope`; a join on a handle whose scope has exited is a defined runtime
failure, the backstop for the handle a callee stores through a function value. Because
the close runs in the scope's own task, a deterministic scope charges a child result's
cleanup to the scope body's task and admits an effectful result whether it is joined or
not; the channel rule of the previous record stands, since a channel identity is not
scope-owned.

## Rejected

- **Keeping the refusal.** Sound, but it refused joined effectful tasks inside
  deterministic scopes for a reason that was the runtime's ambiguity, not the program's.
- **Letting the last side close the result and charging both.** The checker could charge
  the close to both the child and the dropper, but the order of two tasks' effects would
  still depend on the schedule; charging does not fix placement.
- **Retiring a result when its handle count reaches zero.** That is the previous
  behavior; it ties placement to the drop that happens last, which is the schedule.

## Interactions

- **Memory:** an unjoined result lives until its scope exits instead of until its handle
  count reaches zero; the per-scope record drops entries nothing can reach and nothing
  has to close, so a scope that spawns and joins in a loop does not grow. On the
  `green_fanout` memory workload the scope's reference to each result adds one retain and
  one release per task; the retained 2026-09-28 gate counters predate this record and
  the next quiet gate re-measures them.
- **Effects and authority:** none; a close exercises what its cleanup declared.
- **Concurrency:** on an owner's own unwind, the last frame first waits for any child
  that could still deliver a linear result; a deadlock there is recorded as a suppressed
  failure and the unwind continues.
- **Tooling:** `task-escapes-scope` and the updated `nondeterministic-scope`
  explanations; hover and the runtime observations are unchanged.
- **Native and component boundaries:** both native spawn paths register into the scope
  record; the native join helper hands an exited handle to the VM for the failure.
- **Self-hosting:** none.

## Migration status

M1, pre-baseline under [ADR-0126](0126-stability-is-earned-in-stages.md). No accepted
program joined a task after its scope exited; the ordinary heap stays acyclic because the
scope's reference to a result points backward in creation order.

## Acceptance

The fixtures named under Program, the escape refusals
`a_task_handle_cannot_outlive_its_scope-01` to `-06`, the backstop fixture
`a_join_after_its_scope_exits_fails-01`, the four-state ownership model with `Owner::Scope`
and `Event::ScopeExit`, and the Core rules `[S-SCOPE]`, `[S-CLEANUP-PLAN]`, `[R-JOIN]` and
`[R-SCOPE]` with their fixtures in [core-index.md](../formal/core-index.md).

## Rationale

Structured concurrency already makes a scope the owner of its children's lifetimes; a
child's result is the one thing it did not own. Giving it that ownership fixes where a
leftover result is closed by construction, which is what a deterministic scope needs,
and keeps every handle inside the lexical structure the scope guarantees.

## Revisit if

An accepted program needs a task handle to outlive its scope, or the longer lifetime of
unjoined results moves a memory-gate row past its bound. The first needs a record that
defines who owns a result after its scope; the second is a measurement to re-run before
any change.
