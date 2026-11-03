# Wizzy Spec, 11. Concurrency (v0.2)

This chapter defines `scope`, `spawn`, `Task<T>`, `Channel<T>`, failure and cancellation,
preemption, `scope deterministic`, and how values cross between tasks.

Decision: [ADR-0005](../decisions/0005-colorless-concurrency.md), amended by
[ADR-0018](../decisions/0018-research-pass-refinements.md) and
[ADR-0071](../decisions/0071-identity-payloads-require-data.md),
[ADR-0080](../decisions/0080-uses-projects-nominal-captures.md),
[ADR-0083](../decisions/0083-one-runtime-driver.md), and
[ADR-0132](../decisions/0132-a-resource-may-move-between-tasks-atomically.md). Design:
[design/concurrency.md](../design/concurrency.md).

Concurrent work in Wizzy runs as green tasks: units of work that the runtime schedules
itself, rather than the operating system. No function is marked for them. There is no
`async`, no `await`, and no async function type: **any function may suspend**.

`scope`, its `deterministic` mode, `spawn`, one handle type, and one channel type are the
whole concurrency surface.

## `scope`

```wzi no-parse
scope { ... }
```

`scope` is an expression whose value is the value of its block. It is the structure that
makes concurrency safe: **no task outlives the scope that owns it**, and every task is
owned. Leaving the scope (by running off the end, by `return`, by `break` or `continue`
out of it, or by a panic) first waits for every task the scope started to have finished,
failed, or been cancelled, and then closes every result of those tasks that no `join`
took. There is no way to leak a running task: a scope is left while one is still alive
only when nothing in the program can run at all, and that task then passes to the scope
above, or, in the root's own scopes, stays there while the program reports the deadlock,
as the end of this section says.

A scope retires its children between its body's owners and the owners older than the
scope ([chapter 12](12-resources.md#every-exit-cleans-up)). On every exit (running off the
end, `return`, `break`, `continue`, a failing `try`, a panic, a resource limit,
cancellation, `exit`, or a child's failure) the owners the scope's body acquired are
closed first, newest first. Then the children retire: the scope waits for every one of
them, a task cancelled before it started closes what it took, and the results no `join`
took are closed. Only after that are the owners that were live when the scope opened
closed, newest first, when the exit leaves them too. A child's failure keeps this order:
the checkpoint that delivers it starts the owner's unwind, and the results are closed in
this same position, after the body's owners. If every task blocks while a scope waits for
its children on the way out, the deadlock is suppressed on the failure that started the
unwind and reported once, and the results the children already delivered are still
closed before the older owners. If a task's children still cannot run when the task
itself finishes unwinding, they pass to the scope that started that task, which owns
them from then on: its owner waits for them and reports their failures. The root's own
scopes close the results their children delivered while they still hold the scope, and wait
again if a close lets a child run; only when nothing can run and no delivered result is
left do the stuck children stay where they are while the program reports the deadlock.

## `spawn`

```wzi
spawn expression
```

`spawn e` starts `e` on a new green task and immediately returns a `Task<T>`, where `T`
is the type of `e` and must satisfy `Transfer`. The expression is not evaluated at the point
of the `spawn`; it is evaluated on the new task.

`spawn` must appear **lexically inside a `scope` in the same function or closure body**.
A `spawn` with no enclosing `scope` is a compile error, and a closure body does not
inherit the scopes around where it was written, because it does not run there:

```text
error[spawn-outside-scope]: `spawn` needs an enclosing `scope`
```

`spawn e` captures like an escaping closure ([chapter 5](05-functions.md)): everything it
uses from the enclosing frame that has **`Copy`** is copied when the task is created. A
linear value it uses, such as a resource, must satisfy `Transfer` and **moves** into the
task: the parent's binding is unavailable after the `spawn`, exactly as after any move, and
a task that is cancelled before it starts closes what it took. A spawned task therefore
cannot share mutable state with its parent by accident, so the only channel for sharing
is a `Channel`, and it is spelled out.

## `Task<T>`

```wzi
let t = spawn work(id)
let value = t.join()
```

`join` suspends the calling task until the task has produced its value, then returns it.
Joining a task that has already finished returns its value without suspending. When `T`
has `Copy`, joining twice returns the value twice: `Task<T>` is a handle to a result, not a
one-shot. When `T` is linear, `Task<T>` is linear too ([chapter 12](12-resources.md)), so
`join` moves the result out once and a second `join` is `use-after-move`.

A task's result belongs to the scope that started the task. When the scope exits, on any
path, it first waits for its tasks to finish or be cancelled, and then closes every result
no `join` took, in its own task and in spawn order. Under a deadlock, a result that passes
to the scope above with its task is closed there. A handle therefore cannot outlive its
scope. A handle that is the value of its scope, that is stored in a binding declared
outside the scope (by assignment, through `&`, or by a mutating method such as `push`),
that is returned or propagated by `try` out of the function, or that is captured by a
closure that does any of these, is `task-escapes-scope`:

```text
error[task-escapes-scope]: `kept` outlives the scope that started this task, so it cannot hold its handle
```

A `let` holds what its value holds, a `var` may hold anything from the scope it is
declared in, and a closure parameter anything from the scope the closure is written in.
A value whose type is `Transfer` holds no handle, so a joined result leaves its scope freely.
The check does not follow a handle through a function value it is passed to: a callback
that stores a handle in a binding outside the scope is not refused, and joining that
handle after the scope has exited panics with
`joined a task after the scope that started it exited` rather than closing its result a
second time.

`Task<T>` requires `T: Transfer`. It has `Copy` exactly when `T` does, and none of `Data`,
`Transfer`, `Show`, `Eq`, `Ord`, or `Hash` ([chapter 10](10-traits.md)): it is a handle,
not identity-free data. It is an ordinary value otherwise, so a `List<Task<T>>` is how
fan-out is written:

```wzi
scope {
    var tasks: List<Task<Int>> = []
    for x in xs {
        tasks.push(spawn expensive(x))
    }
    for t in tasks {
        out.push(t.join())
    }
}
```

## Failure and cancellation

A task that panics does not just kill itself. A task that reaches the
[call-depth limit](07-errors.md#guest-call-depth-budget) follows the same rule:

1. Its scope records the failure.
2. Every sibling in that scope, and everything they started, is **cancelled**.
3. The scope's owner observes the failure at its next **checkpoint**, waits for every
   structural child to retire, and propagates the typed cause from the `scope` expression.

Cancellation is **level-triggered**: it is delivered at every suspension point *and* at
every fuel check, so a task in an authority-free computational loop that never blocks is still
cancelled. Nothing a cancelled task could do can discard the cancellation.

Because the VM advances one task transition at a time, the first child failure is the one
the scope propagates. A later failure can arise only from shielded cleanup and is attached
as a suppressed reason, so there is no error-group value to aggregate. A
`Result`-returning task is a value like any other: it returns `Err(...)` through `join()`
and cancels nobody.

## Declared depth and task roots

[ADR-0137](../decisions/0137-call-depth-is-a-declared-execution-budget.md)
gives each task its own guest-call count under one immutable execution limit. A child
inherits that limit, not parent occupancy or the inherited spawn trace. Its root call, the
[spawn thunk](07-errors.md#guest-call-depth-budget), is admitted atomically before
runnable publication; a pending child owns that permit even if cancelled before start.
Task retirement releases its own permits once, and task-slot reuse starts fresh.
Join/scope add no guest call; parked parent calls remain occupied. There is no aggregate
task quota or total-memory/step bound in this rule.

Yield, park, wake, native/VM transfer and continuation resume preserve the same call owners.
Renewable scheduling fuel remains separate. At a pre-transfer checkpoint a pending cancel
or scope failure is delivered first; after argument transfer admission and entry fuel are
atomic before a body step or yield. Implicit close entry is exempt, while ordinary helpers
inside it consume the task's remaining allowance, with no fresh cleanup budget.

Simulation/replay records the declared limit and refuses a different-limit replay before
execution. Successful deterministic runs with equal limits retain schedule independence;
different legal schedules need not choose the same first failure. The [runtime
record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/guest-depth-runtime-2026-09-05.md) retains the executed small-budget
and child-replay observations with their own scopes beside the passing independent
transition reference.

## Preemption

Scheduling is **fuel-based**. Every green task runs a budget of reductions, counted at
call entries and loop back-edges, and then yields to the scheduler. Straight-line code
between back-edges is finite, so every Wizzy loop is preemptible and no program can starve
another by refusing to cooperate.

The v0.2 scheduler runs one task at a time with a FIFO ready queue. Its scheduling
policy is deterministic for the same ready tasks and events; host I/O and other external
inputs can still vary between runs.

That is a property of *this* scheduler, and it is **not a language guarantee**. A future
scheduler may run tasks in parallel and interleave them differently, and a program that
depends on today's order is depending on an implementation detail. The implemented
`scope deterministic` contract
([ADR-0030](../decisions/0030-deterministic-simulation.md),
[ADR-0083](../decisions/0083-one-runtime-driver.md)) is different and stronger: it requires the
same result under any schedule, which is Kahn's discipline and is what makes replay and
property testing meaningful. Schedule-determinism says the current runtime picks one
order; schedule-independence says the order does not matter.

## `scope deterministic`

```wzi no-parse
scope deterministic {
    ...
}
```

This is the same structured scope with a schedule-independence check. Its full capture
summary may not contain `nondeterministic`, `terminate`, or an unknown fact, and it may not
exercise `time` or `random`. Future `Shared`, actors, and `select` are unavailable inside.

Every channel reachable in the scope has one task owner for send/close and one for
receive, counted by task rather than by site
([ADR-0088](../decisions/0088-deterministic-scopes-count-owners-by-task.md)). The scope
body and each `spawn` body are distinct owners; helper functions forward their parameter's
send/receive roles. A spawn inside a loop is a fresh task every turn, so it conflicts with
itself unless the channel is allocated in the same loop and equally fresh. Two owners in
one role are `nondeterministic-channel`. A call into a function that opens a deterministic
scope may not pass one channel identity into two of its parameter paths
(`deterministic-channel-aliased`): the scope was checked with those paths distinct.
A loop body is checked until the channels each binding can hold stop growing, so a binding
reassigned in one turn counts in the next; a loop that has not settled after eight turns
treats what still grows as an unknown channel (`deterministic-channel-unknown`).
Recursion is bounded the same way. A recursive call from the same spawn site and loop, with
no new arguments or type arguments, yields what the walk in progress has found, and that
function is walked again until this stops growing; what still grows after eight turns is an
unknown channel. A call with new arguments is walked, up to eight repeated functions on one
call path. Past that it is an unknown channel, and from then on in the scope so is any
recursive call with new arguments, so a helper that passes a freshly allocated channel down
its own recursion is refused. A call by the same task with equal arguments reuses a walk
that already finished, if that walk spawned nothing, was passed no closure, and yields no
channel allocated in it or in a recursive walk it depends on. More than 16,384 walks of
functions and closures in one scope or function scan make further calls unknown channels,
and an unknown channel from a function scan can enter a later scope. A value's type is
followed path by path for 4,096 steps; any struct or enum past that holds unknown channels,
and each close it can reach runs with an unknown value. A spawn
under a recursive call is one task per call: it conflicts with itself on a channel not
allocated under that call, and inside a loop the channel must also be fresh for the loop.
A channel a deeper level returned counts as allocated under the call. Its tasks retire with
their lexical scope before the return, so no two run at once.
Blocking single-writer/single-reader edges make message order independent of which
runnable task the driver chooses.

Every operation that crosses the runtime driver also has one task owner across the
scope; helpers forward that role. This prevents two tasks from reordering stdout,
filesystem, or other host-observable operations even when their channel edges are lawful.

A value still in a channel when its last handle goes is closed by the task that drops
that handle, and inside the scope which task that is depends on the schedule. So a `send`
in the scope whose payload holds a resource whose cleanup exercises authority is
`nondeterministic-scope`, naming the channel and the resource, unless the scope drains
that channel on every normal path: a `while let Some(v) = ch.receive()` loop, `ch` a name
holding that channel, whose body has no `break`, `return` or `try`, written as a
statement of the scope body (or of a block, `scope` or `spawn` block written as a
statement there) with no `break`, `continue`, `return` or `try` before it. The loop ends
only on `None`, so the channel is closed and empty. A payload whose cleanup exercises no
authority is admitted: where it is closed cannot be observed.

A task result needs no such rule. The scope that started the task closes what no `join`
took as it exits, in its own task, so which task runs that cleanup does not depend on the
schedule; only a deadlock that passes the task to the scope above moves it to that scope's
owner. A task whose result's cleanup exercises authority is admitted, joined or not,
and that cleanup counts for the scope body's task.

For successful executions with equal declared limits, the language requires the scope's
result and observable effect sequence to be identical under every scheduler strategy.
Abnormal outcomes retain structured-failure behavior and are outside this determinism
contract; since cancellation is delivered at suspension points, cleanup of a value whose life never crosses one is
panic-only and outside the scope's facts, while cleanup reachable from cancellation or
`exit` stays inside them. That includes the payload a cancelled `send` still owns and the
delivery a cancelled `receive` or `join` never handed over: each is closed by, and counted
for, the task that made the call. The checker, production/simulation/replay driver, and relation
are implemented for the current surface. The call-depth extension has passing independent
reference and transition controls; the runtime record scopes current validation and remaining
qualification. The contract is `specified` by
[Core D-CONTRACT](../formal/core.md#7-deterministic-scopes), not proved.

## `Channel<T>`

```wzi
let ch: Channel<Int> = channel(capacity)
```

`channel(n)` makes a channel that buffers `n` messages. The type argument comes from
context, which is why the annotation above is written. Its payload must satisfy `Transfer`:
a channel cannot own a function, task, channel, or capability, or a value containing one,
and a resource it carries moves through it.

| Operation | Meaning |
| --- | --- |
| `ch.send(v)` | suspends while the channel is full, then hands over `v` |
| `ch.receive()` | suspends while the channel is empty and open; `Some(v)`, or `None` once it is closed and drained |
| `ch.close()` | no further `send`; receivers drain what is left and then read `None` |

A capacity of `0` is a **rendezvous**: a `send` completes only once a receiver is already
waiting for the message. Sending on a closed channel is a panic; a negative capacity is a
panic. Closing an already-closed channel is allowed.

`Channel<T>` has `Copy` whatever `T` is, because the channel, not the handle, owns what is
in flight, and none of the other derived traits. Handles may still be kept in ordinary
structs and collections; the `Transfer` restriction applies when an identity owns a
payload, not to ordinary value storage.

A program in which every task is blocked cannot make progress, and says so rather than
hanging:

```text
panic: every task is blocked: the program cannot make progress
```

## Crossing between tasks

A value crosses to another task when it is sent on a channel, captured by `spawn`, or
returned from a spawned task. Its type decides how ([chapter 10](10-traits.md)): `Data`
crosses by copy and the sender keeps its own value; a `Transfer` resource crosses by move
and the sender's binding is gone. The copy is semantic: the runtime moves storage that
nothing else shares and otherwise lets both sides share it until one of them writes, and
no program can observe which happened.

At every handoff exactly one side owns a moved value. The sender owns it until the
channel buffer, a waiting receiver, the new task or the task's handle takes it, and that
owner holds it until a receiver, the task body or a `join` takes it in turn. Whatever
interrupts a handoff (cancellation, a panic, a closed channel, or a refused task) leaves
the value with the side that owned it last, and that side closes it as it unwinds. A
channel that is dropped with messages still buffered closes each resource it holds when
its last handle goes, in the task that drops that handle. A task result no one joins is
held by the scope that started the task, which closes it when it exits, in the scope's
own task. Nothing closes a value twice
and nothing leaves one unclosed. These rules are `implemented` and `tested` on the VM and
the native tier against an independent model of the four states a moved value passes
through, sender-owned, in flight, receiver-owned and retired, in which a task result in
flight is owned by its scope; no proof is claimed, and the tree walker refuses concurrent
programs.

`send`, `receive`, and `join` close the payload they are left holding when they fail, so
like any operation whose cleanup depends on its type argument they are called, not passed
as values (`effect-polymorphic-value`). A send of a bound collection or `Bytes` that the sender
reads again may copy it; the `large-send` warning names that send.

## Runtime boundary

- **Suspending inside a builtin's callback: closed.** `map` and `filter` are prelude
  functions written in Wizzy, on `List` and on `Option` alike, so a callback that blocks
  parks like anything else. No builtin calls back into Wizzy any more, and the host-stack
  edge is gone rather than narrowed.
- **Cancellation delivery and shielded cleanup are implemented.** Cancellation is
  level-triggered; one re-entrant unwind machine runs every structural cleanup plan under
  a shield and preserves later cleanup failures as suppressed reasons.
- **`scope deterministic` and one runtime driver are implemented.** Production,
  simulation, replay, seeded and PCT scheduling all cross the same driver interface.
- **Detaching a task is unbuilt.** `Shared<T>` and actors are scheduled for M6, after the
  public preview ([ADR-0135](../decisions/0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md),
  [design/concurrency.md](../design/concurrency.md)).
- **The test-only tree walker does not implement concurrency.** Green tasks are a VM
  facility; this deliberate boundary says:
  `structured concurrency needs the bytecode VM`.
