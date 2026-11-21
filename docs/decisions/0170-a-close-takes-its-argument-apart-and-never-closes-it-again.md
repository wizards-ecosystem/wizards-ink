# ADR-0170: A close takes its argument apart and never closes it again

- Status: accepted
- Amended by: [ADR-0182](0182-scope-deterministic-leaves-the-language.md) (the determinism analysis it names is gone; effects still model the cleanup)
- Date: 2026-10-25
- Supersedes: [ADR-0025](0025-resource-cleanup.md) (Consequences: what a `close` must do
  with its own argument)
- Amends: [spec 11](../spec/11-concurrency.md) and [spec 12](../spec/12-resources.md), and
  [Core](../formal/core.md) `[R-UNWIND]`, `[R-SCOPE]`, `[R-CANCEL]` and `[R-DEADLOCK]`,
  adding `[S-CLOSE]`; [ADR-0163](0163-a-scope-owns-its-childrens-leftover-results.md) in
  where a scope's exit sits in its frame's cleanup order, where an unwinding owner waits for
  its children, and which scope owns a child that still cannot run when its owner has
  finished unwinding

## Problem

ADR-0025 states the rule for a resource's own `close` as a consequence of implicit
cleanup: "`close` has to consume its argument on every path (`resource-close-escape`)".
It names the danger, infinite recursion, but not what counts as consuming. The checker
read it as any by-value use. A `close` could therefore move its argument into a binding,
an `Option`, a list, a tuple, a call such as `finish(v)` or `close(v)`, or `_`. Every one
of those hands the argument back to implicit cleanup, which calls the same `close` on it
again, forever.

The rule also says nothing about a `close` that fails before it consumes its argument,
for example by panicking after a check of one of its fields. Its frame still owned the
argument. The VM's cleanup plan named the parameter like any other owner, so the
unwind closed the argument again, re-entering the `close` that had just failed. Leaving
the parameter out of the plan instead leaked every linear field the argument held: an
`Outer` holding an `Inner` would never close the `Inner`.

The same work exposed an ordering fault at scope exits. A `return`, `break`, `continue`
or failing `try` closed every owner the frame held before it left the scopes it was
inside, and an unwinding frame closed all its owners before its last frame waited for
children. An owner that was live before a `scope` was therefore closed ahead of the
captures and results of the scope's children, against the reverse ownership order every
other exit follows.

Three more gaps sat in the same unwind. A child blocked for good when its owner's last
frame finished was left in a scope nothing owned, so a failure it raised later, woken by
that owner's remaining cleanup, reached no one and its result was closed by no task. The
deadlock was raised in whichever task parked last, so a root parked in a wait never ran its
unwind before the machine reported. And no rule said where a cancelled task that reaches
its last return before any checkpoint takes the cancellation.

## Program

[`a_close_takes_its_argument_apart_only_with_its_constructor-01.wzi`](https://github.com/wizards-ecosystem/wizards-ink/blob/1ccfc9136/crates/wizc/tests/fixtures/embedded/programs/resources/a_close_takes_its_argument_apart_only_with_its_constructor-01.wzi)
through [`-11`](https://github.com/wizards-ecosystem/wizards-ink/blob/1ccfc9136/crates/wizc/tests/fixtures/embedded/programs/resources/a_close_takes_its_argument_apart_only_with_its_constructor-11.wzi)
each hand a `close`'s argument back to itself: through `let _`, a binding, `Some`, a list, a
tuple, a binding arm, a branch that takes it apart on one path only, a helper call, a
wildcard parameter, and `close(v)` itself. Each is refused with `resource-close-escape`.
[`-12`](https://github.com/wizards-ecosystem/wizards-ink/blob/1ccfc9136/crates/wizc/tests/fixtures/embedded/programs/resources/a_close_takes_its_argument_apart_only_with_its_constructor-12.wzi)
takes arguments apart in a `let`, a `match` with a literal field and in the parameter
itself, and [`-13`](https://github.com/wizards-ecosystem/wizards-ink/blob/1ccfc9136/crates/wizc/tests/fixtures/embedded/programs/resources/a_close_takes_its_argument_apart_only_with_its_constructor-13.wzi)
with an or-pattern; both print the same lines on the tree walker, the VM and the native
tier.

[`a_failing_close_never_closes_its_own_argument_again-01.wzi`](https://github.com/wizards-ecosystem/wizards-ink/blob/1ccfc9136/crates/wizc/tests/fixtures/embedded/programs/resources/a_failing_close_never_closes_its_own_argument_again-01.wzi)
fails a `close` before it takes its argument apart, at normal scope end; `-02`, `-03` and
`-04` do the same under a panic, `exit` and the call-depth limit, `-05` inside a
cancelled child, and `-06` where the failing `close` traps. [`-07`](https://github.com/wizards-ecosystem/wizards-ink/blob/1ccfc9136/crates/wizc/tests/fixtures/embedded/programs/resources/a_failing_close_never_closes_its_own_argument_again-07.wzi)
and [`-08`](https://github.com/wizards-ecosystem/wizards-ink/blob/1ccfc9136/crates/wizc/tests/fixtures/embedded/programs/resources/a_failing_close_never_closes_its_own_argument_again-08.wzi)
fail a `close` whose argument holds another resource, directly and through a type
parameter, and show that field closed once.

[`a_scope_retires_its_children_before_older_owners-01.wzi`](https://github.com/wizards-ecosystem/wizards-ink/blob/1ccfc9136/crates/wizc/tests/fixtures/embedded/programs/concurrency/a_scope_retires_its_children_before_older_owners-01.wzi)
through [`-14`](https://github.com/wizards-ecosystem/wizards-ink/blob/1ccfc9136/crates/wizc/tests/fixtures/embedded/programs/concurrency/a_scope_retires_its_children_before_older_owners-14.wzi)
leave a scope by panic, `exit`, `return`, `break`, `continue`, a failing `try`, the
call-depth limit, a child's failure, a child failure inside a `close`, a deadlock met
during the unwind, a cancelled child's late result, cancellation of the task that owns
the scope, and a task whose stuck children pass to the scope that started it, each with
an owner older than the scope and one its body made.
[`-15`](https://github.com/wizards-ecosystem/wizards-ink/blob/1ccfc9136/crates/wizc/tests/fixtures/embedded/programs/concurrency/a_scope_retires_its_children_before_older_owners-15.wzi)
through [`-27`](https://github.com/wizards-ecosystem/wizards-ink/blob/1ccfc9136/crates/wizc/tests/fixtures/embedded/programs/concurrency/a_scope_retires_its_children_before_older_owners-27.wzi)
pin the hand-over and the deadlock: a failing task's stuck child passes to the root's
scope, where the root closes its last frame's owners before it waits for the child again
(`-15`); a root held for a child's failure takes the deadlock at its next step (`-16`); a
root parked at a scope's end, in a `join` and in a `receive` takes it at that operation
(`-17`, `-20`, `-21`); a cancelled owner's older `Sender` frees one of its parked children
and the other passes up (`-18`); a hand-over under the call-depth limit suppresses the
child's later panic on the deadlock (`-19`); a `close` that blocks again during the
deadlock's unwind fails with the deadlock without reporting it twice (`-22`); with the
root's own panic primary, the owners its unwind cancels pass their stuck children up, two
levels in `-24` (`-23`, `-24`); a cancelled child that reaches its last return holding a
linear `Token` closes it once in its own unwind (`-25`); the unwinding root parks inside an
older owner's `close` until the child it frees answers (`-26`); and a root that leaves a
scope a failing `close` opened, with one child still stuck, closes the result the other
child delivered (`-27`). Each reports the deadlock exactly once.

The rule sits under [ADR-0125](0125-wizzy-is-frontier-first-human-first-and-evidence-bound.md)'s
evidence-bound stance: ADR-0025's sentence stood without a program that showed what
consuming meant, and these programs are that evidence.

## Decision

A resource's own `close` consumes its argument only by taking it apart with the
resource's own constructor pattern, in its parameter, in a `let`, or in a `match` on the
argument whose every arm is that constructor; an or-pattern counts when every alternative
is that constructor. It must do so on every path that returns. Any other move of the
argument, a binding or wildcard pattern for the whole argument, and a wildcard parameter
are `resource-close-escape`. A `close` that fails before taking its argument apart never
closes that argument again: after the `close`'s other owners are cleaned, the argument's
linear fields are each cleaned once, in reverse field order, under the primary or
suppressed cause like any other cleanup. Once taken apart, the fields are ordinary owners
of the `close` body. A scope retires its children between its body's owners and the
owners older than the scope, on every exit: normal end, `return`, `break`, `continue`, a
failing `try`, a panic, a resource limit, cancellation, `exit` and a child's failure. The
body's owners close first, then the scope waits for its children and closes what they
left and the results no `join` took, then the older owners close. A deadlock met while a
scope waits for its children is suppressed on the failure that started the unwind and
reported once: a failure that is or already carries the deadlock gains no second copy from
a later wait of its own or from a child's failure attached to it, and the results already
delivered are still closed on the way out. When nothing can run, the unwinding owners
parked at a scope their unwind is leaving are woken one at a time, innermost first, and
each wait ends; an owner blocked inside a `close` its cleanup runs stays blocked like any
other task. Then a root parked in a wait is woken and receives the deadlock at the
operation it waits in, or at its next step when it is held for a child's failure, so its
unwind runs before the machine reports. Once an unwinding owner's last frame has closed
its own owners, it waits for its children again while any task can run; children that
still cannot run pass, with their results, to the scope whose child the
owner is, which owns them from then on and receives their failures. At the root the owner
first closes the results delivered to the scope while it still holds the scope and waits
again if a close made a child runnable; the children are left only when nothing can run at
all and no delivered result is left to close. A cancelled task that reaches its last return
before a checkpoint receives the cancellation there, and its own unwind cleans the result
it never delivered.

## Rejected

- **Re-close the argument when a `close` fails.** The `close` that just failed runs again
  on the same value. A `close` that fails deterministically re-enters itself without end,
  and one that fails intermittently may run its side effects twice.
- **Refuse every destructure and let the compiler finish the argument.** A `close` then
  cannot hand a field resource to its own consumer, as `-12` does with `close(h)`, or
  choose its work by matching a field, and the compiler would silently pick how each field
  ends, which is the finalizer ADR-0015 rules out.
- **Treat the argument as one leaf already closed.** Nothing re-enters, but every linear
  field of a failing `close`'s argument leaks: the `Inner` in `-07` is reachable from no
  other owner and would never close.
- **Keep any by-value use as consuming and detect re-entry at run time.** A `close` that
  hands its argument to a helper or a container still re-enters through implicit cleanup;
  the checker can see every such move, so a run-time guard would turn a compile-time
  error into a failure in production.
- **Leave a child that still cannot run in a scope nothing owns.** A failure it raises
  later reaches no one and its result is closed by no task; except at the root, a scope
  above is always there to own it.

## Interactions

- Memory: the VM's cleanup plan names a `close`'s argument in its own `retiring` field,
  never among its owners; the verifier refuses a plan that claims the argument as an
  owner, and the register stays allocated while any plan can reach it. The tree walker
  cleans a running `close`'s argument structurally in the same position.
- Effects and determinism: both analyses still model the cleanup of a failing `close`'s
  argument as a call of that same `close`, not as the field closes the runtime performs.
  This is a stated limitation of this record; neither analysis is changed by it.
- Authority: none beyond the effects row.
- Concurrency: a scope's exit is placed in its frame's reverse ownership order on every
  exit, which [ADR-0163](0163-a-scope-owns-its-childrens-leftover-results.md) left
  unstated for named exits and unwinds; its wait on an owner's own unwind moves from the
  last frame to the frame that opened the scope, and a child that still cannot run when
  its owner finishes passes to the scope above, the one case in which a task outlives the
  scope that started it. A child failure inside a scope that a `close` opens during an
  unwind fails that `close` and is suppressed on the primary. The root's wait after closing
  a delivered result cannot be reached in M1: a spawn result is `Transfer`, and no
  `Transfer` value can wake a task, so its fixture arrives with `Shared<T>` and actors in M6.
- Tooling: none. The diagnostic code is unchanged; its messages say which move handed the
  argument back.
- Native and component boundaries: the native tier and the VM agree on every program
  above. The tree walker agrees on the `close` programs except `-05`, which spawns; it
  refuses `scope`, so `-05` and the scope programs run on the VM and the native tier only.
- Self-hosting: none.

## Migration status

M1, pre-baseline under [ADR-0126](0126-stability-is-earned-in-stages.md). A `close` that
consumed its argument by moving it elsewhere never terminated when cleanup reached it, so
no working program relied on it; nothing migrates.

## Acceptance

`a_close_takes_its_argument_apart_only_with_its_constructor`,
`a_failing_close_never_closes_its_own_argument_again` and
`a_scope_retires_its_children_before_older_owners` in [`crates/wizc/tests/resources.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wizc/tests/resources.rs),
with the programs above, on the tree walker, the VM and the native tier where each test
names them. `a_cancelled_child_fails_its_cancellation_boundary_at_its_last_return` in
[`crates/wizc/tests/coverage.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wizc/tests/coverage.rs) and
`a_cancelled_child_records_its_cancellation_at_its_last_return` in
[`crates/wizc/tests/runtime_observations.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wizc/tests/runtime_observations.rs) place `-10`'s last-return cancellation at the
return of its spawned thunk, and `a_deep_chain_of_stuck_owners_reports_one_deadlock` in
`crates/wizc/src/vm/exec.rs` wakes a chain of a thousand stuck owners and reports one
deadlock.

## Rationale

Implicit cleanup calls a resource's `close` on whatever owner still holds the resource,
so the only way out of that loop is for the resource to stop existing as a whole. Taking
it apart with its own constructor is the one operation that does that and leaves every
field an ordinary owner, so the chain of closes ends at fields that have their own. The
same view answers the failing case: the argument is the value this `close` was already
ending, so its fields are what is left to clean, not the argument. Placing a scope's exit
in its frame's ownership order is the existing reverse-acquisition rule applied to the
children a scope owns, with no separate ordering for concurrency.

## Revisit if

Real resources need a `close` that delegates its whole argument to another function, with
evidence that taking it apart at the `close` and passing the fields cannot express the
teardown, or the effect analysis gains a model of field-by-field cleanup that makes the
stated limitation removable.
