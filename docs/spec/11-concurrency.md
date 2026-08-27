# Wizzy Spec — 11. Concurrency (v0.2)

Decision: [ADR-0005](../decisions/0005-colorless-concurrency.md), amended by
[ADR-0018](../decisions/0018-research-pass-refinements.md) and
[ADR-0071](../decisions/0071-identity-payloads-require-data.md). Design:
[design/concurrency.md](../design/concurrency.md).

Wizzy has green threads, and no function is coloured for them. There is no `async`, no
`await`, and no async function type: **any function may suspend**, and the ones that
never do pay nothing for the ones that do.

Two keywords, one handle type, one channel type. That is the whole surface.

## `scope`

```wzi no-parse
scope { ... }
```

`scope` is an expression whose value is the value of its block. It is the structure that
makes concurrency safe: **no task outlives the scope that started it**. Leaving the scope
— by running off the end, by `return`, by `break` or `continue` out of it, or by a panic
— first waits for every task the scope started to have finished, failed, or been
cancelled. There is no way to leak a running task, because there is no way to leave the
scope while one is still running.

## `spawn`

```wzi
spawn expression
```

`spawn e` starts `e` on a new green thread and immediately returns a `Task<T>`, where `T`
is the type of `e` and must satisfy `Data`. The expression is not evaluated at the point
of the `spawn` — it is evaluated on the new thread.

`spawn` must appear **lexically inside a `scope` in the same function or closure body**.
A `spawn` with no enclosing `scope` is a compile error, and a closure body does not
inherit the scopes around where it was written, because it does not run there:

```text
error[spawn-outside-scope]: `spawn` needs an enclosing `scope`
```

`spawn e` captures like an escaping closure ([chapter 5](05-functions.md)): everything it
uses from the enclosing frame is a **copy**, taken when the task starts. A spawned task
therefore cannot share mutable state with its parent by accident — the only channel for
sharing is a `Channel`, and it is spelled out.

## `Task<T>`

```wzi
let t = spawn work(id)
let value = t.join()
```

`join` suspends the calling thread until the task has produced its value, then returns it.
Joining a task that has already finished returns its value without suspending, and
joining twice returns it twice — `Task<T>` is a handle to a result, not a one-shot.

`Task<T>` requires `T: Data` and itself has none of the five derived traits
([chapter 10](10-traits.md)): it is not identity-free data, showable, comparable,
orderable, or hashable. It is an ordinary value otherwise, so a `List<Task<T>>` is how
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

A task that panics does not just kill itself:

1. Its scope records the failure.
2. Every sibling in that scope, and everything they started, is **cancelled**.
3. The scope's owner sees the failure at its next **checkpoint** and the panic
   propagates outward from the `scope` expression.

Cancellation is **level-triggered**: it is delivered at every suspension point *and* at
every fuel check, so a task in a pure computational loop that never blocks is still
cancelled. Nothing a cancelled task could do can discard the cancellation.

Because cancellation is immediate, at most one child failure ever exists, so there is no
error group to aggregate. A `Result`-returning task is a value like any other: a failing
task in that sense returns `Err(...)` through `join()` and cancels nobody.

## Preemption

Scheduling is **fuel-based**. Every green thread runs a budget of reductions — counted at
call entries and loop back-edges — and then yields to the scheduler. Straight-line code
between back-edges is finite, so every Wizzy loop is preemptible and no program can starve
another by refusing to cooperate.

The v0.2 scheduler runs one thread at a time with a FIFO ready queue, so a program's
interleaving is **schedule-deterministic**: the same program prints the same lines in the
same order on every run and every machine.

That is a property of *this* scheduler, and it is **not a language guarantee**. A future
scheduler may run threads in parallel and interleave them differently, and a program that
depends on today's order is depending on an implementation detail. The accepted but
unimplemented `deterministic` scope design
([ADR-0030](../decisions/0030-deterministic-simulation.md),
[ADR-0031](../decisions/0031-liveness.md) §4) is different and stronger: it requires the
same result under any schedule, which is Kahn's discipline and is what makes replay and
property testing meaningful. Schedule-determinism says the current runtime picks one
order; schedule-independence says the order does not matter.

## `Channel<T>`

```wzi
let ch: Channel<Int> = channel(capacity)
```

`channel(n)` makes a channel that buffers `n` messages. The type argument comes from
context, which is why the annotation above is written. Its payload must satisfy `Data`:
a channel cannot own a function, task, channel, resource, or a value containing one.

| Operation | Meaning |
| --- | --- |
| `ch.send(v)` | suspends while the channel is full, then hands over `v` |
| `ch.receive()` | suspends while the channel is empty and open; `Some(v)`, or `None` once it is closed and drained |
| `ch.close()` | no further `send`; receivers drain what is left and then read `None` |

A capacity of `0` is a **rendezvous**: a `send` completes only once a receiver is already
waiting for the message. Sending on a closed channel is a panic; a negative capacity is a
panic. Closing an already-closed channel is allowed.

Like `Task<T>`, `Channel<T>` has none of the derived traits. Handles may still be kept in
ordinary structs and collections; the `Data` restriction applies when an identity owns a
payload, not to ordinary value storage.

A program in which every thread is blocked cannot make progress, and says so rather than
hanging:

```text
panic: every task is blocked: the program cannot make progress
```

## What is not here yet

- **Suspending inside a builtin's callback — closed.** `map` and `filter` are prelude
  functions written in Wizzy, on `List` and on `Option` alike, so a callback that blocks
  parks like anything else. No builtin calls back into Wizzy any more, and the host-stack
  edge is gone rather than narrowed.
- **Observable cancellation and shielded cleanup.** A cancelled task is dropped where it
  stands. Shielding teardown needs the deferred re-entrant unwind/cleanup machinery shared
  with panic and process exit.
- **`deterministic` scopes and the two-driver scheduler seam.** Their semantics are
  accepted, but their concrete scope spelling and the schedule-independence checker/runtime
  are unresolved or unimplemented. The syntax-lock handoff records both the surface-law
  gap and the work required to close and implement it.
- **Detaching a task**, `Shared<T>`, and actors are v0.3
  ([design/concurrency.md](../design/concurrency.md)).
- **The tree-walker does not implement any of this.** It is v0.1's reference backend,
  frozen there, and says so:
  `structured concurrency needs the bytecode VM: drop `--tree-walk``.
