# Wizzy Spec, 11. Concurrency (v0.2)

This chapter defines `scope`, `spawn`, `supervise`, `Task<T>`, `Channel<T>`, failure and
cancellation, preemption, and how values cross between tasks.

Decision: [ADR-0005](../decisions/0005-colorless-concurrency.md), amended by
[ADR-0018](../decisions/0018-research-pass-refinements.md) and
[ADR-0071](../decisions/0071-identity-payloads-require-data.md),
[ADR-0080](../decisions/0080-uses-projects-nominal-captures.md),
[ADR-0083](../decisions/0083-one-runtime-driver.md),
[ADR-0132](../decisions/0132-a-resource-may-move-between-tasks-atomically.md), and
[ADR-0182](../decisions/0182-scope-deterministic-leaves-the-language.md), and
[ADR-0198](../decisions/0198-a-supervised-body-is-a-task-and-its-fault-is-a-value.md). Design:
[design/concurrency.md](../design/concurrency.md).

Concurrent work in Wizzy runs as green tasks: units of work that the runtime schedules
itself, rather than the operating system. No function is marked for them. There is no
`async`, no `await`, and no async function type: **any function may suspend**.

`scope`, `spawn`, one handle type, and one channel type are the whole concurrency surface.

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
closed before the older owners. Such a scope is waited for again once the task has closed
everything it owns, nested scopes innermost first. If the children still cannot run then,
they pass to the next scope the task left this way, and from the last one to the scope that
started that task, which owns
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

## Supervised domains

`supervise [policy] { body }` runs its body as the single child task of a scope the
expression opens, and evaluates to `Result<T, Fault>` ([chapter 7](07-errors.md#supervised-domains)).
Where a `scope` raises its first child's failure at its owner, a supervised scope hands it
to its owner as a value once the child has retired:

1. The body starts like a spawned expression: captures copied or moved, a fresh guest-call
   count, its result `Transfer`. No enclosing `scope` is needed.
2. A panic or resource limit in the body ends the body's task by the usual shielded
   unwind. The failure is stored in the domain, the owner waits for the domain to be
   quiet, and the expression becomes `Err(fault)` instead of raising.
3. With `restart(limit: n)` the domain then starts the body again as a fresh child, up to
   `n` times. Incarnations never overlap, because the next one starts only after the
   previous one has retired.
4. Cancellation is not a fault. A supervisor that is cancelled cancels its body and
   the expression yields no value, as any other wait does. A supervisor that unwinds for any
   reason before it takes a fault its domain already holds drops that fault, with every `close`
   panic suppressed on it. A failure that had not reached the domain is reported.

A `supervise` inside a task is an ordinary expression there, so a supervisor can run in a
`spawn`ed task or inside another supervised body.

## `Task<T>`

```wzi
let t = spawn work(id)
let value = t.join()
```

`join` suspends the calling task until the task has produced its value, then returns it.
Joining a task that has already finished returns its value without suspending. `join`
consumes the handle and moves the result out, so a second `join` is `use-after-move`
whatever `T` is.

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
A callback cannot keep a handle past its scope either: a closure that stores one in a
binding outside the scope captures a linear value (`resource-captured`).

`Task<T>` requires `T: Transfer`. It has none of `Copy`, `Data`, `Transfer`, `Show`, `Eq`,
`Ord`, or `Hash` ([chapter 10](10-traits.md)), whatever `T` is: it is a handle, moved like a
resource ([chapter 12](12-resources.md)), and it never crosses to another task. A spawned task
that captures one is `resource-captured`, and no channel carries one, so only the task that
owns the scope joins or [cancels](#cancelling-a-task) its tasks. It is an ordinary value
otherwise, so a `List<Task<T>>` is how fan-out is written:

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
2. Every sibling in that scope, and everything they started, is **cancelled**. A task the owner
   still starts there, before the checkpoint that raises the failure, is cancelled before it runs.
3. The scope's owner waits for every child of the scope to retire and raises the failure at
   its next **checkpoint**, so it propagates the typed cause from the `scope` expression.

An owner that is inside a `close`, or already unwinding, when a scope it opened earlier fails
is not interrupted: the cleanup finishes first, waits on channels and the host included. A
scope the `close` itself opened fails into that `close` in the usual way. When several of an
owner's scopes have failed, it raises the failure of the outermost one whose children have
all retired, and the others are attached as suppressed reasons as their scopes retire,
innermost first.

Cancellation is **level-triggered**: it is delivered at every suspension point *and* at
every fuel check, so a task in an authority-free computational loop that never blocks is still
cancelled. A cancellation that arrives while a `close` runs is delivered when that cleanup ends. Nothing a cancelled task could do can discard the cancellation.

A foreign call is not a checkpoint: a call into a [component](15-foreign-boundaries.md#instantiating-a-component),
and every callable it enters, runs to completion on its task, and a cancellation requested
during it is delivered at the next checkpoint after it returns. A component's trap is a failure
of the calling task like any other and cancels its siblings the same way.

Because the VM advances one task transition at a time, the first child failure is the one
the scope propagates. A later failure can arise only from shielded cleanup and is attached
as a suppressed reason, so there is no error-group value to aggregate. A
`Result`-returning task is a value like any other: it returns `Err(...)` through `join()`
and cancels nobody.

## Cancelling a task

Decided by
[ADR-0233](../decisions/0233-a-scopes-owner-cancels-a-task-through-its-handle.md). The scope's
owner stops a task it no longer needs with `cancel`. A consumer that has read enough stops an
endless producer:

```wzi
fn naturals(out: Channel<Int>) {
    var n = 1
    loop {
        out.send(n)
        n += 1
    }
}

fn sum_first(count: Int) -> Int {
    let numbers: Channel<Int> = channel(4)
    scope {
        let producer = spawn naturals(numbers)
        var total = 0
        for _ in 0..count {
            total += numbers.receive() ?? 0
        }
        producer.cancel()
        total
    }
}
```

A timeout is the clock and `cancel` composed: the work and a timer race to send into one
channel, and the owner takes the first message and cancels both:

```wzi
fn answer_within(ms: Int) -> Int? uses time {
    let first: Channel<Int?> = channel(2)
    scope {
        let work = spawn first.send(Some(slow_answer()))
        let timer = spawn {
            time.sleep_ms(ms)
            first.send(None)
        }
        let answer = first.receive() ?? None
        work.cancel()
        timer.cancel()
        answer
    }
}
```

A scope that needs one answer from several searches cancels the rest once one has it:

```wzi
fn find_shard(shards: List<List<Int>>, wanted: Int) -> Int? {
    let replies: Channel<Int?> = channel(shards.len())
    scope {
        var searches: List<Task<()>> = []
        for index in 0..shards.len() {
            let shard = shards[index]
            let search = spawn {
                let hit = shard.contains(wanted)
                replies.send(if hit { Some(index) } else { None })
            }
            searches.push(search)
        }
        var found: Int? = None
        for _ in 0..shards.len() {
            if let Some(Some(index)) = replies.receive() {
                found = Some(index)
                break
            }
        }
        for search in searches {
            search.cancel()
        }
        found
    }
}
```

1. `t.cancel()` consumes the handle and returns `()`. It never suspends, and like `close` it
   first takes a cancellation or scope failure pending for the caller. Cancelling a task that
   has finished, or is already cancelled, changes nothing. There is no form that cancels a whole
   scope: its tasks are cancelled through their handles.
2. Only the task that owns the scope can cancel, because only it holds the handles (see
   [`Task<T>`](#taskt)). A task cannot cancel itself or its parent, and nothing cancels by name.
3. The cancelled task receives the cancellation at its next checkpoint, as in
   [failure and cancellation](#failure-and-cancellation): a suspension point, a loop's
   back-edge, a call, or the return of a foreign call it is in. It unwinds as on any exit
   ([chapter 12](12-resources.md#every-exit-cleans-up)): the tasks it started are cancelled and
   waited for, and its owners are released newest first where their blocks would have released
   them. A task cancelled before it starts closes what it captured.
4. No code can catch, convert or ignore a cancellation, and `supervise` gives no `Fault` for it.
   Cleanup is the only code that runs because of it, and it runs shielded: a `close` may wait,
   send or spawn, and the cancellation stays pending until it has finished. A cancellation is not
   a failure: the scope records nothing, no sibling is cancelled and nothing is reported. A
   `close` that panics during the cancelled unwind is a failure, and its scope handles it as a
   child's panic. So is a child's panic that a `scope` of the cancelled task had recorded and not
   yet raised, also when a `supervise` encloses that `scope`: the failure had not reached the
   domain, so nothing contained it. A fault a domain already holds is dropped
   ([supervised domains](#supervised-domains)).
5. The canceller gets nothing back, and the handle is gone, so a cancelled task is never joined:
   `join` after `cancel` is `use-after-move`. A result the task had already delivered stays with
   the scope, which closes it as it leaves. The scope's exit waits for the cancelled task to
   finish its cleanup; to wait sooner, start the task in an inner `scope`.
6. A timer that sleeps needs `time`, or a `time.Clock` delegated into it. An absolute deadline is
   `time.monotonic_ms() + ms`, and the timer sleeps for what is left. `cancel` itself adds no
   effect and needs no capability.

Supervised work that may need cancelling is started as a task, `spawn supervise { ... }`, and
that task is cancelled; the body is not restarted. How far a task runs between `cancel` and its next checkpoint depends on the schedule, and the
language promises nothing about it.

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
execution. Different legal schedules need not choose the same first failure. The [runtime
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
depends on today's order is depending on an implementation detail. Today a plain `scope`
therefore repeats given the same external events, and the language promises no result
under a different schedule. Whether and how a program can ask for that promise under
multicore is a decision for M6's design
([ADR-0182](../decisions/0182-scope-deterministic-leaves-the-language.md)). Replay and
seeded schedule testing ([ADR-0030](../decisions/0030-deterministic-simulation.md),
[ADR-0083](../decisions/0083-one-runtime-driver.md)) need no such promise: they fix or
explore the order from outside the program. Ordinary seeded simulation uses a
10,001-choice priority horizon and FIFO afterward, giving runnable tasks progress
even when a higher-priority task keeps yielding.

`wzi test --schedules N --seed S` runs each selected test in a simulated world under N
seeded PCT schedules, beginning at seed S. A FIFO run at each seed sets that sample's
choice horizon. PCT controls choices through that horizon and FIFO continues afterward. Every
sampled run is replayed with its decisions and effect trace. Each
assertion is judged under its own schedule. A failure names its seed, so the same
command with `--schedules 1 --seed S` repeats that sampled schedule. `--simulation FILE`
loads the initial host world for these runs ([ADR-0256](../decisions/0256-test-samples-simulated-schedules.md)).

## `Channel<T>`

```wzi
let ch: Channel<Int> = channel(capacity)
```

`channel(n)` makes a channel that buffers `n` messages. The type argument comes from
context, which is why the annotation above is written. Its payload must satisfy `Transfer`:
a channel cannot own a function, task, channel, or capability, or a value containing one,
and a resource it carries moves through it. A capability crosses only inside `Delegated<C>`
(`spawn work(delegate(dir))`): a capability captured by a `spawn`, or any value holding one outside
`Delegated` (an `Option`, a tuple, a collection, a struct field), is `capability-crossing` unless
each use of it is the argument of `delegate`. So is a function value that may hold one. A spawned
task may capture a function value only when its type is written without `uses`, or when it is
bound once with `let` to a closure literal that captures no capability and no such function value.
A parameter, a `var`, a field, or a closure that captures one of those has unknown provenance and
is refused unless a function parameter carries a `transfer fn` proof. At each direct call, that
parameter takes a closure whose captures are both `Copy` and `Transfer`, a named function with no
environment, or another proved `transfer fn` parameter. An unknown function value is refused;
its effect row is still forwarded. A declaration with such a parameter is called directly because
an ordinary function value cannot hold the transfer contract
([ADR-0247](../decisions/0247-a-transferable-callback-keeps-its-effects.md)). A value whose type
is a type parameter may be a capability, so a spawned task captures
one only when the parameter is bounded `Transfer`, which no capability satisfies; without the bound
it is `missing-bound`. The rule judges what the task captures from outside: a closure the task
writes may use the task's own locals, a capability it received included, and a closure that uses a
capability of the parent is refused however deeply it is nested.

A function type written without `uses` holds no capability, so a function value of one may
cross. Its parameters and result describe the values passed when it is called. A closure
takes such a type (as a field, a payload, an element, a result, or an argument
whose parameter type nests it) only when it captures nothing the rule above refuses, and here a
`delegate` written in its body exempts nothing: the body runs later, in whichever task calls it.
Otherwise it is `capability-crossing` there, naming the captured value: delegate it first and hand
over the value (`let handed = delegate(caps)`), pass the capability in as a parameter, or give the
type a `uses` clause. [ADR-0211](../decisions/0211-a-function-type-with-no-uses-holds-no-capability.md)
specifies this check. The row of a local `let`,
annotated or not, is inferred, so a closure held there is refused where it would cross instead.
A channel cannot carry a function value at all, so a send needs no separate rule.
A `supervise` body follows the same rule for a capability it names, which crosses only inside
`Delegated<C>`; it may hold a function value of any provenance, because it runs inside its
owner's extent.

| Operation | Meaning |
| --- | --- |
| `ch.send(v)` | suspends while the channel is full, then hands over `v` |
| `ch.receive()` | suspends while the channel is empty and open; `Some(v)`, or `None` once it is closed and drained |
| `ch.close()` | no further `send`; receivers drain what is left and then read `None` |

A capacity of `0` is a **rendezvous**: a `send` completes only once a receiver is already
waiting for the message. Sending on a closed channel is a panic; a negative capacity is a
panic. Closing an already-closed channel is allowed. `close` belongs to the sending side and
says the stream is complete. A receiver that wants no more does not close the channel: the
scope's owner [cancels](#cancelling-a-task) the producer. A `send` first takes a cancellation
pending for its task, so a producer cancelled before its channel is closed never reaches the
panic, and `producer.cancel()` followed by `close()` ends the other receivers' loops safely.

`Channel<T>` has `Copy` whatever `T` is, because the channel, not the handle, owns what is
in flight, and none of the other derived traits. Handles may still be kept in ordinary
structs and collections; the `Transfer` restriction applies when an identity owns a
payload, not to ordinary value storage.

A program in which every task waits on another task cannot make progress, and says so
rather than hanging:

```text
panic: every task is blocked: the program cannot make progress
```

A task waiting on the host, such as an `accept` no peer has claimed yet, is different: a
real host cannot know that no peer will act, so the program keeps waiting there. Only a
simulated host, as in `wzi test --simulation`, knows from its script that the operation will
never complete, and reports the deadlock.

## Crossing between tasks

A value crosses to another task when it is sent on a channel, captured by `spawn`, or
returned from a spawned task. Its type decides how ([chapter 10](10-traits.md)): `Data`
crosses by copy and the sender keeps its own value, and so does a value that is `Copy` and
`Transfer` but not `Data`, a `Secret` or anything holding one; a `Transfer` resource crosses by
move and the sender's binding is gone. The copy is semantic: the runtime moves storage that
nothing else shares and otherwise lets both sides share it until one of them writes, and
no program can observe which happened.

At every handoff exactly one side owns a moved value. The sender owns it until the
channel buffer, a waiting receiver, the new task or the task's handle takes it, and that
owner holds it until a receiver, the task body or a `join` takes it in turn. Whatever
interrupts a handoff (cancellation, a panic, a closed channel, or a refused task) leaves
the value with the side that owned it last, and that side closes it as it unwinds. A
channel that is dropped with messages still buffered closes each resource it holds, oldest
first, when the binding, parameter or value holding its last handle is released: at the end of
that binding's block, at the return of that by-value parameter's function (a temporary handle
passed by value is that parameter), at the end of the loop iterating a temporary that holds it,
in the cleanup sequence of the task that releases it ([ADR-0209](../decisions/0209-observable-cleanup-is-lexical.md)). A handle
held by a struct, a closure or a value of a type parameter counts the same way. A task result no one joins is
held by the scope that started the task, which closes it when it exits, in the scope's
own task. Nothing closes a value twice, and in a program that finishes nothing is left
unclosed, except what a task holds while it is blocked inside a `close` when the program
reports a deadlock: cancellation cannot interrupt a cleanup, so that task and what it holds
stay where they are. These rules are `implemented`, `tested` on the VM and the native tier
by the corpus programs in `crates/wizc/tests/programs/laws/` and those that move resources
between tasks, such as `examples/v0.3/pipeline.wzi`, and `argued` as T10 and T11 in
[Wizzy Core's argued cases](../formal/arguments.md#law-3-transfer-and-cleanup).

`send`, `receive`, and `join` close the payload they are left holding when they fail, so
like any operation whose cleanup depends on its type argument they are called, not passed
as values (`effect-polymorphic-value`). A send of a bound collection or `Bytes` that the sender
reads again may copy it; the `large-send` warning names that send.

## Runtime boundary

- **Suspending inside a builtin's callback: closed.** `map` and `filter` are prelude
  functions written in Wizzy, on `List` and on `Option` alike, so a callback that blocks
  parks like anything else. No builtin calls back into Wizzy any more, and the host-stack
  edge is gone rather than narrowed. A native binding's callback is the one entry back in,
  and it is closed the same way: it runs through the dirty entry with no scheduler turn, only
  a callable that cannot suspend is accepted (`callback-suspends`), and a failure inside it is
  raised at the binding call that made the entry ([chapter 15](15-foreign-boundaries.md)).
- **Cancellation delivery and shielded cleanup are implemented.** Cancellation is
  level-triggered; one re-entrant unwind machine runs every structural cleanup plan under
  a shield and preserves later cleanup failures as suppressed reasons.
- **One runtime driver is implemented.** Production, simulation, replay, seeded and PCT
  scheduling all cross the same driver interface.
- **Detaching a task is unbuilt.** `Shared<T>` and actors ([chapter 16](16-actors.md), designed) are scheduled for M6, after the
  public preview ([ADR-0135](../decisions/0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md),
  [design/concurrency.md](../design/concurrency.md)).
