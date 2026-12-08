# ADR-0233: A scope's owner cancels a task through its handle

- Status: accepted
- Date: 2026-12-07
- Extends: [ADR-0005](0005-colorless-concurrency.md) (cancellation gets a trigger besides a sibling's
  failure), [ADR-0198](0198-a-supervised-body-is-a-task-and-its-fault-is-a-value.md) (a cancelled body is
  still no fault)
- Amends: [spec/10](../spec/10-traits.md) and [spec/11](../spec/11-concurrency.md) (`Task<T>` loses `Copy`; a handle is joined once),
  [formal/core.md](../formal/core.md) (the trait table, `[R-JOIN]`, `[R-CANCEL]`, `[R-SEND]`)
- Reaffirms: [ADR-0209](0209-observable-cleanup-is-lexical.md) (a cancelled task cleans up lexically),
  [ADR-0182](0182-scope-deterministic-leaves-the-language.md) (no schedule promise)

## Problem

Wizzy cancels a task only when a sibling fails. A program that has what it needs from a task that is still
running, a producer of an endless stream, a slow search another search has beaten, work past its deadline,
has no way to stop it except by failing: the skill audit of 2026-12-07 wrote "two tasks and a channel in a
scope with cancellation" and needed three repairs, ending with a `supervise` around a `panic("enough")` and
the answer smuggled out through a second channel. The consumer cannot close the channel instead, because a
producer's next `send` on a closed channel panics. The runtime half already exists: delivery is
level-triggered at every checkpoint, the one unwind runs every cleanup under a shield, and a cancelled
task's handoffs leave each value with one owner (ADR-0132). Only the trigger, and what each side observes,
are undecided.

## Program

- [examples/v0.2/concurrency.wzi](../../examples/v0.2/concurrency.wzi): `produce` stops only because it
  knows its count in advance and closes the channel itself; a consumer that decides when to stop has no
  form.
- [examples/future/cancellation.wzi](../../examples/future/cancellation.wzi): the three programs this
  record makes ordinary: a consumer that stops an endless producer, an answer within a deadline, and a
  scope that cancels its other searches once one has answered.

```wzi no-parse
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

## Decision

**A task is cancelled by `task.cancel()`, which consumes its handle; a `Task<T>` is never copied and never
crosses to another task, so only the task that owns the scope can cancel or join it; the cancelled task
unwinds at its next checkpoint as any cancelled task does, and its scope swallows the cancellation; `send`
on a closed channel stays a panic, and a producer is stopped by cancelling it; a timeout is a race between
the work and a timer in a channel, followed by `cancel`.**

1. **The trigger.** `fn cancel<resource T>(task: Task<T>)` is a prelude function, written `t.cancel()`. It
   consumes the handle and returns `()`. It is a checkpoint, as `close` is (a pending cancellation or scope
   failure of the caller is delivered first), and it never suspends. Cancelling a task that has retired or
   is already cancelled does nothing more. There is no scope-level form: the tasks a scope still runs are
   cancelled by cancelling their handles, `for t in tasks { t.cancel() }`.
2. **Who may cancel.** `Task<T>` has none of the derived traits, whatever `T` is: it is neither `Copy` nor
   `Transfer`, so a handle is moved, `join` or `cancel` consumes it, a spawned task or a supervised body
   cannot capture it (`resource-captured`), and no channel can carry it. Every handle therefore stays in
   the task that runs its scope's owner, until the scope ends (`task-escapes-scope`). That task is the only
   one that can cancel the child, and it cannot cancel itself or an ancestor, because it never holds their
   handles. There is no task identity, no "cancel the current task" and no ambient cancel. A second `join`,
   and a `join` after `cancel`, are `use-after-move` for every `T`, not only for a linear one.
3. **Delivery.** The existing rule, unchanged: a cancelled task receives the cancellation at its next
   checkpoint, which is every suspension point, every loop back-edge and every function entry, and after a
   foreign call returns; a task parked in a wait leaves it in the same step. It begins the one unwind
   (`[R-UNWIND]`): its open scopes cancel their children and wait for them, and every owner its frames hold
   is released newest first at the lexical place ADR-0209 fixes, a resource by its `close`. Cancelling a
   task that has not started closes what it captured.
4. **Cancellation is neither a panic nor a value.** No code can catch, convert, defer or discard it:
   Wizzy has no handler, `supervise` does not turn it into a `Fault` (ADR-0198) and does not restart its
   body, and a polling query such as `is_cancelled()` does not exist. The one code that runs because of it
   is cleanup, which runs shielded: a `close` may suspend, send, spawn inside a nested scope and finish
   while the cancellation stays pending, and it is delivered again once the shield falls. Unlike a panic it
   records no failure, cancels no sibling, is rendered nowhere and is swallowed by the scope that started
   the task. Unlike an error value it is not in the task's type and the task's code never sees it. A
   cleanup that fails during the cancelled unwind is a failure: it reaches the scope as a child failure
   (`[R-CHILD-FAIL]`), so a bug in a `close` is never swallowed with the cancellation.
5. **What the canceller observes.** Nothing comes back: the handle is gone, so there is no result to read
   and no cancelled state to test. A result the task delivered before the cancellation stays with the
   scope, which closes it as it leaves, as for any result no `join` took. The scope's exit waits for the
   cancelled task to finish its cleanup; a program that must wait earlier starts the task in an inner
   `scope` and leaves it.
6. **Channels.** `send` on a closed channel remains a panic, and `receive` still returns `None` once the
   channel is closed and drained. `close` belongs to the sending side: it says the stream is complete. A
   receiver that wants no more values does not close; the owner cancels the producer. A sender with a
   pending cancellation receives it at the send's checkpoint before the send looks at the channel, so
   `producer.cancel()` followed by `numbers.close()`, which ends the other receivers' loops, can never make
   the producer panic.
7. **Timeouts.** A deadline is the clock and cancellation composed, with nothing added: the work and a
   timer each send into one channel, the timer after `time.sleep_ms(ms)`, the owner takes the first
   message and cancels both. The timer needs `time` (ambient) or a `time.Clock` delegated into it, as any
   sleep does. An absolute deadline is `time.monotonic_ms() + ms`, and the timer sleeps for what is left
   of it.
8. **Effects and authority.** `cancel` adds no effect and needs no capability: holding the handle is the
   authority, and only the owner holds it. Its summary carries `state`, as `close` does; nothing about
   cancellation appears in `uses`.
9. **`supervise`.** A supervised body has no handle. Supervised work that may need cancelling is started as
   a task, `spawn supervise { ... }`, and that task is cancelled: the body is cancelled, is not restarted,
   and gives no `Fault` (`[R-DOMAIN-FAIL]`).
10. **Actors.** The actor record, ADR-0232 (proposed alongside this one), owns in its item 6 a caller cancelled in an actor's line or during its turn, and a task cancelled through its
    handle is such a caller; this record adds no case. A turn has no handle, so `cancel` never reaches one.
11. **Simulation and replay.** The cancel is a step of the canceller: it asks the driver nothing, so a
    replay reproduces it from the recorded choices, and the observation trace records it as a transition
    naming its target. How far the target runs before its next checkpoint depends on the schedule, like
    any interleaving, and PCT explores it; no program may depend on it (ADR-0182).
12. **Multicore.** The mark is a flag the target reads at its checkpoints, and a parked target leaves its
    wait by the path a scope failure's cancellation already takes. G-093's "cancellation under migration"
    covers it and adds no obligation. A running target stops within one fuel slice of its own.
13. **Core.** `[R-CANCEL-TASK]` is the trigger; `[R-CANCEL]` says how any cancelled task's retirement
    reaches its scope; `[R-JOIN]` loses the second join; `[R-SEND]` states the checkpoint order; the trait
    table gives `Task(tau)` no trait. The oracle runs them, and the engines are judged by it
    ([ADR-0224](0224-a-core-machine-is-the-oracle-the-engines-are-checked-against.md)).

## Rejected

- **`join` returns `Option<T>`**, as Tokio's `JoinHandle` returns `Result<T, JoinError>`. Every join of
  every program pays for a case only a cancelling program has, and a caller that never cancels must still
  write what a `None` means. Item 2 makes the case unreachable instead of typed.
- **Copyable handles, a `cancel` that leaves the handle, and a `join` of a cancelled task that panics.** A
  sibling holding a copy could cancel a task the owner then joins, and the owner's program would fail for
  something another task did: a bug would surface far from its cause. It also makes cancellation
  ambient within a scope.
- **A scope-level cancel**, Trio's `nursery.cancel_scope.cancel()`, Swift's `group.cancelAll()`, Java's
  `StructuredTaskScope.shutdown()`. A Wizzy `scope` has no name to call it on; giving it one is syntax,
  and a loop over the handles already does the job. A Trio cancel scope also cancels the owner's own code
  between its lines; in Wizzy that code is moved into a task, which is the one unit of cancellation.
- **A value-returning `send`**, as Rust's `mpsc::Sender::send` returns `Err(SendError(v))`. It is a second
  way to stop a producer, every send site gets a result to handle, and a send after the sending side's
  own `close` is a protocol bug that would become a value by accident. Rust needs it because a dropped
  receiver is its only stop signal.
- **Cooperative cancellation**: a flag the task polls (Swift's `Task.isCancelled`, C#'s
  `CancellationToken`, Go's `ctx.Done()`). Code that never polls is never stopped, and a token passed
  through every signature is viral. Level-triggered delivery already stops every task at its next
  checkpoint.
- **Cancellation as a catchable exception**, Kotlin's `CancellationException` and Haskell's asynchronous
  exceptions. A `catch` written for errors swallows it, Haskell needs `mask` and `bracket` because one can
  arrive between any two instructions, and Wizzy has no exceptions to add it to.
- **`cancel` waits for the task to retire**, Kotlin's `cancelAndJoin`. Cancelling a group in a loop would
  run their cleanups one after another; the scope's exit already waits for all of them together, and an
  inner scope gives the earlier wait.
- **A timeout construct or deadline type**, Trio's `move_on_after`, Java's `joinUntil`. It is a second
  mechanism for what the clock and `cancel` compose; it can be reconsidered if programs repeat the race
  enough to earn it (Revisit if).
- **Cancel when the handle is dropped**, as dropping a Rust future does. A cancellation would happen at a
  place the text does not show.

## Interactions

- **Memory:** none. A cancelled task's owners are released by the existing unwind; a handle is a moved
  value with nothing to close.
- **Effects:** `cancel` is in no `uses` clause and has the `state` behaviour; `suspend` is unchanged.
- **Authority:** the handle is the authority to cancel, and item 2 keeps it in the owner's task; no
  capability is involved, and a timer's sleep needs `time` as any sleep does.
- **Concurrency:** items 3 to 12. ADR-0132's handoff states are unchanged: a cancelled sender, receiver or
  joiner keeps what it owned, as `[R-CLOSE-CHANNEL]` already says. G-092's model gains the trigger as one
  more source of cancellation.
- **Tooling:** the observation trace gains a cancel transition naming the canceller and the target, which
  G-097's cancellation ancestry reads. `use-after-move` on a `join` after `cancel` names the `cancel`.
- **Native and component boundaries:** a task inside a foreign call sees the cancellation when the call
  returns (`[R-DIRTY]`); native code calls the shared scheduler's cancel as it calls its join.
- **Self-hosting:** the Wizzy compiler spawns no task; its type table (`compiler/src/world.wzi`) gives
  `Task` no trait, as stage 0 does. The change lands where ADR-0225 item 3 puts a language change.

## Migration status

Pre-baseline under [ADR-0126](0126-stability-is-earned-in-stages.md); unreleased semantics need no epoch
([ADR-0104](0104-unreleased-semantics-need-no-migration-epoch.md)). `cancel` is a new prelude name. A
program that joined a handle twice, or let a sibling join it, is refused (`use-after-move`,
`resource-captured`) rather than changed in meaning, and is rewritten to join once in the owner. Until the
implementation lands, [spec/11](../spec/11-concurrency.md#runtime-boundary) marks the feature unbuilt and the
programs above stay in `examples/future/`.

## Acceptance

The three programs of `examples/future/cancellation.wzi` move into the corpus and run on the VM and native
code, judged by the Core machine. The law matrix of
[formal/arguments.md](../formal/arguments.md#matrix-1) gains rows for a task cancelled through its handle
while blocked in a send, while running a loop, before it starts, and while its `close` suspends, and for a
cancelled task whose `close` panics; each holds one owner and one close under every schedule the oracle
sweep explores. A refused program pins `use-after-move` on `join` after `cancel`.

## Rationale

Trio's argument decides delivery: cancellation must be level-triggered and scoped, delivered at every
checkpoint until the cancelled work has left, with cleanup shielded ("Timeouts and cancellation for
humans", "Notes on structured concurrency"). Wizzy already took that half. What Trio scopes by a `with`
block, Wizzy scopes by a task, because a task is already the unit a `scope` waits for and the unit
`supervise` isolates; that keeps the surface at one function. Swift's `Task.cancel` and task groups
confirm that a structured runtime cancels through the handle and that a group's cancel is a loop over its
children; Swift's cooperative flag is what Wizzy's checkpoints replace. Java's `StructuredTaskScope` keeps
fork, join and shutdown to the owner thread, which is the authority rule of item 2. Go's `context` and C#'s
`CancellationToken` show that cancellation authority should be explicit and that a deadline is the clock
composed with cancellation, and also what a cooperative, viral token costs. Erlang's exit signals show
that killing isolated work asynchronously is safe when nothing is shared, and links show what unstructured
kill rights become without a tree. Kotlin's `CancellationException` and Haskell's asynchronous exceptions
show why cancellation must not be an exception code can catch, and why delivery must be restricted to
known points so that acquisition and handoff need no `mask`. Rust's `mpsc` returns the value of a failed
send because a dropped receiver is its only stop signal; with an owner that cancels, Wizzy keeps Go's
panic on a send after close.

Sources, from prior knowledge and not re-read for this record: N. J. Smith's two essays named above and
the Trio documentation on cancel scopes and shielding; Swift's SE-0304 (structured concurrency); the
Kotlin coroutines guide on cancellation; Go's `context` package documentation; .NET's documentation on
cancellation in managed threads; Erlang's reference manual on processes and exit signals; JEP 453
(structured concurrency); Marlow, Peyton Jones, Moran and Reppy, "Asynchronous exceptions in Haskell"
(PLDI 2001); Rust's `std::sync::mpsc` documentation.

## Revisit if

- Programs in the corpus or the ecosystem repeat the timeout race often enough that a library function
  would remove it; that is evidence for a `time` helper, still built on `cancel`.
- A program needs a handle in a second task, such as a watchdog that cancels a sibling; that is evidence
  for a transferable handle and the authority rule it would need.
- A measured program waits on many cancelled tasks' cleanups in a way an inner scope cannot express.
