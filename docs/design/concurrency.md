# Colorless concurrency

Wizzy runs concurrent work on green tasks, lightweight threads its own runtime schedules,
and no function is marked for them: there is no `async` keyword, and any function may
suspend.

A task is started with `spawn` inside a `scope`, and the scope does not finish until
every task it started has finished, failed, or been cancelled. This page records why the
design is shaped that way, how preemption, failure, and cancellation work, and which
parts are built.

Decision: [ADR-0005](../decisions/0005-colorless-concurrency.md), amended by
[ADR-0018](../decisions/0018-research-pass-refinements.md) after the research pass
([research/runtime.md](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/runtime.md)) and by
[ADR-0071](../decisions/0071-identity-payloads-require-data.md). Suspension, cleanup,
capture facts, and the runtime boundary are completed by
[ADRs 0078, 0080, 0082, and 0083](../decisions/README.md). Tasks and the unified unwind and
driver are built on the VM. The normative surface
is [spec/11](../spec/11-concurrency.md); actors and `Shared<T>` are later work.

## No function coloring

There is no `async` keyword, no `await`, and no async function type. **Any function may
suspend** (network, disk, sleep, channel receive); the runtime schedules green tasks
Go/BEAM-style. The compiler infers an internal `suspend` fact ([effects.md](effects.md))
that never appears in `uses` clauses and retains it in the full capture summary.
ADR-0078 supersedes the
historical `@nosuspend` proposal: non-suspension is inferred and checked only where a
consumer requires it, with no assertion syntax.

## Preemption: fuel, not signals

Scheduling is **fuel-based, BEAM-style**: every green task gets a budget of 4000 reduction
units, decremented and checked at **call entries and loop back-edges**;
exhaustion yields to the scheduler. Straight-line code between back-edges is finite, so
guest work between checkpoints is bounded without per-instruction cost, and *every*
Wizzy loop is preemptible, with no Go-style async-signal machinery. This does not bound
the wall-clock duration of a synchronous host callback. The design has builtins declare a
fuel cost; none declares one today.
The VM and native code implement those checkpoints. The compiler marks each loop's one
back-edge in WIR-M (`BackEdge`, or `IncrementInt` for an exclusive range), both engines charge
fuel there and at function entries only, and the verifier refuses a body with a cycle that passes
no back-edge. The tree walker is a sequential test-only reference and does not expose the
concurrency surface.

Foreign calls run "dirty": unpreemptible, not a cancellation point, with a cancellation requested
during one delivered at the next checkpoint after it. A native binding call and a component call
are implemented that way on the VM ([ADR-0195](../decisions/0195-a-native-binding-is-a-contract-called-through-a-closed-shape-table.md)),
and a callback enters Wizzy through `[R-DIRTY]` only. A native crash is FD-13 and not supervisable.
The boundary is delivered under [ADR-0128](../decisions/0128-there-are-two-foreign-boundaries.md). Current host
callbacks and compiled Wizzy execution do not establish foreign-call behavior
([delivery stages](../decisions/0155-milestone-evidence-follows-delivery-stages.md)).

## Declared call depth is separate from fuel

[ADR-0137](../decisions/0137-call-depth-is-a-declared-execution-budget.md) and
[spec/07](../spec/07-errors.md#guest-call-depth-budget) define the accepted per-task
guest-call budget. The [runtime record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/guest-depth-runtime-2026-09-05.md) is
its implementation evidence, and [STATUS.md](../../STATUS.md) states what holds today. The
shared semantic owner sits below backend representations, outside `RuntimeDriver` and
capability grants.

The immutable limit defaults to 65,536; each child inherits configuration and starts its
own count, with a thunk-root permit reserved before runnable publication. Parent occupancy
and inherited spawn traces never consume child depth. Pending-child cancellation and task
slot reuse retire/start exactly once. Parent calls stay occupied while parked; join and
scope add none. This adds no live-task or total-created-task quota.

Save/install, yield, wake and native continuation transfer retain the same permits. They
are not another call or a fresh allowance. A native continuation that yields stays on its
frame across the scheduler's turn with its nested calls, permits and tree arena; a
checkpoint that delivers a cancellation or a failed scope first hands it to VM frames, so
the failure starts at the innermost frame's program point and the unwind sees every frame.

Native code starts a task at `spawn` without leaving compiled code. A helper reserves the
thunk's root permit in the child's own count, publishes the task handle to the parent, and
queues the task; the VM registers queued tasks in spawn order before it acts on the chunk
that started them, so no scheduler choice, checkpoint or failure falls between a spawn and
its registration. A refused root starts nothing: the spawn leaves compiled code and the VM
refuses it before publication, as for any spawn. A native closure task's first chunk runs
with the task's heap context active, a defensive measure: no drop inside a native first
chunk is known, and any there would defer to the task's own queue under the scheduler's
per-turn budget. A first chunk that returns completes the task
without a VM frame; any other outcome gives it its ordinary task frame, which takes that
chunk's result at its next step. Ordinary guest helpers remain budgeted during
shielded cleanup; implicit close entry is exempt, with no raised emergency budget.
Entry admission/fuel follows Core's ownership-transfer boundary, including native summaries.

A child resource limit takes the same first-failure/sibling-cancellation/quiescence route
as panic, preserving its typed FD-08 cause and suppressed cleanup. It reaches the scope's
owner as a raise, or a `supervise` around the child as a `Fault` of kind `ResourceLimit`
([ADR-0198](../decisions/0198-a-supervised-body-is-a-task-and-its-fault-is-a-value.md)).
Replay binds the immutable limit and refuses mismatches; it never automatically retries.
Different legal schedules need not meet the same first failure.

## Structured tasks: `spawn` + `scope`

```wzi
fn dashboard(id: Int) -> Page uses fs.read {
    scope {
        let profile = spawn load_profile(id)
        let orders = spawn load_orders(id)
        let friends = spawn load_friends(id)
        render(profile.join(), orders.join(), friends.join())
    }
}
```

- `spawn expr` starts the expression on a new green task and returns a
  `Task<T>`; `task.join()` suspends until the value is ready.
- `scope { }` is the structure: **no task outlives the scope that owns it**. Leaving the
  scope, normally or by early return or an abnormal signal, first guarantees every child
  task has completed, failed, or been cancelled; a child that still cannot run when its
  owner has finished unwinding under deadlock passes to the scope above
  ([spec 11](../spec/11-concurrency.md)). This is `argued` as T7 in [the argued cases](../formal/arguments.md#law-4-supervision-and-quiescence) and `implemented` on the VM.
- A task's result belongs to its scope, so no handle outlives it either: the scope closes
  every result no join took as it leaves, and a handle the checker sees leave the scope
  is `task-escapes-scope`.
- A `try`-style failing task returns its `Result` through `join()` like any value.
- Detaching is designed as a rare, explicit stdlib call that requires a capability, so an
  escaped background task is an authority rather than a default. It is not built.

### Failure and cancellation semantics

The rules follow Trio's structured-concurrency model, stated exactly:

- **First unhandled child failure** cancels all siblings, the scope waits for *every*
  child to finish, then re-raises that first failure. Later failures can arise only from
  shielded cleanup and are attached as suppressed reasons in cleanup order. `Cancelled`
  results of siblings are swallowed by the scope that cancelled them.
- **Cancellation is level-triggered**, delivered at every suspension point *and* every
  fuel check, so even an authority-free spinning loop is cancellable, a case that
  cancellation delivered only at suspension points would miss. Once a scope is cancelled,
  every subsequent checkpoint re-delivers until it exits. User code may observe cancellation (for cleanup) but cannot discard
  it: it propagates on scope exit unless the cancelling scope is the one exiting.
- **Cleanup is shielded.** On cancellation, structural resource cleanup runs in
  deterministic reverse order inside a cancellation-shielded region with ordinary fuel.
  A cancelled task can still flush and close; an all-blocked cleanup remains an
  all-blocked runtime error rather than acquiring a hidden timeout.
- **Channel handoff is atomic.** A send/receive interrupted by cancellation either fully
  transfers the message or leaves it with the sender, `tested` on the VM and the native tier
  (IX-02 in [interactions.md](interactions.md)). [ADR-0132](../decisions/0132-a-resource-may-move-between-tasks-atomically.md)
  extends the rule to moved resources, and G-092's model names the four states a value
  passes through, sender-owned, in flight, receiver-owned and retired, and requires
  exactly one owner and exactly one discharge of the resource obligation at every
  transition, under cancellation, close, panic and abandonment; eventual delivery is not
  the property.
- The accepted foreign-call design does not make FFI calls cancellation points; a task
  blocked in FFI sees cancellation on return. This boundary remains G-077 work.

### Implemented runtime

The production scheduler is **single-threaded with a FIFO ready queue**. Its scheduling
is deterministic; host effects can still change output between runs. Simulation and
replay replace only driver choices; they use the same VM transitions, fuel checkpoints,
host-result mapping, and unwind machine.

- First child failure is primary. Sibling cancellation is level-triggered, and cleanup
  runs under a shield until all structural plans retire.
- The VM host-stack edge is closed. `map`, `filter`, and `sort_by_key` are Wizzy prelude
  functions, so callbacks run on the guest stack and may suspend. No builtin calls back
  into Wizzy.
- A handoff has one owner at every instant. A spawned closure's linear captures move
  into registers of its body as the task starts, and a task cancelled before it starts
  closes them on its entry unwind. A send or receive that fails hands back what it still
  owns: its arguments, unless a completed send gave the value away, and a delivery it
  never took. A channel whose last handle goes hands what it still holds to the machine,
  which closes it before the next instruction runs, or before the frame that released it
  leaves. The program's last frame drains the deferred drops left, at the per-turn
  budget, before it returns, so teardown never finds a value that still needs closing.
  A spawn whose child root is refused admission frees the task slot before anything is
  published, and the spawning frame closes the captures it would have moved. That refusal
  needs a declared call-depth limit of 0, under which `main` itself is refused, so only a
  host entry with guest resource arguments reaches it on the VM and the native tier.
- A task's result belongs to the scope that started it. The scope keeps every child's
  result in spawn order, dropping from that record only what no handle can reach and
  nothing needs to close. A linear task result moves out to its one joiner. When the
  scope exits normally, after its children retire, it marks every handle exited and hands
  the results no join took to the machine, which closes them in the scope's task before
  its next instruction. Every exit leaves a scope in ownership order: a `return`,
  `break`, `continue` or failing `try` closes what the scope's body acquired, exits the
  scope, then closes what was live when it opened. A frame that unwinds out of a scope it
  opened does the same: once the body's owners are closed it waits for every child to
  retire and closes the results no join took, before the owners it held on entry. A
  child's failure takes that unwinding path: the checkpoint that delivers it begins the
  unwind, and the results close after the body's owners, not at the checkpoint. Removing
  a scope during an unwind lowers the cleanup shield for that scope, so a child failure
  in a scope that a `close` opens during the unwind is delivered there, fails that `close`
  and is suppressed on the primary; a failure a retired scope
  stored and had not delivered is suppressed on the primary rather than dropped. If every
  task blocks while an unwind waits for children, the deadlock panic still lets the
  unwinding frames close the results already delivered. A join on an exited handle panics
  instead of closing anything.
- Constant initializers use VM data frames and remain scheduler-atomic. The tree-walker
  evaluates their checked dependency plan iteratively.
- Driver effects, scheduler choices, and host faults share indexed traces. Simulation is
  seeded, PCT scheduling is available for exploration, and replay rejects the first
  byte-visible divergence.

Runtime observations distinguish a quantum yield from an actual park, a runnable
task's queue interval from its wait, and a cancellation checkpoint from delivery.
Wait pairing uses both the task generation and the particular wait instance, so a
stale wake cannot close a later wait. Cancellation and cleanup can abandon a wait or
defer delivery; those transitions are reported explicitly. Synchronous host callback
intervals and native continuation transitions remain separate categories. The
[runtime observation reference](tooling.md#runtime-observations) describes the
implemented report, collection refusals and backend limits. Observation durations
do not strengthen the scheduler's guarantees. The static `suspend` fact covers every
observed park: a function that evaluates `spawn` carries it because its scope waits
for the task, and the runtime tests check each park observed on the bytecode VM and on
the native tier against the summary of the function that contains it, on a run that
succeeds and on one that panics. The tree walker refuses tasks, so it observes no park.

## Host waits

A call that waits on the host (a timer, a read or write on a child's pipe or a socket, a wait for a
child to end, an accept, a connect) parks its task with `WaitReason::Host(op)`. The driver contract has three calls for it:
`submit(op) -> OpId`, `complete(block) -> [Completion]` and `abandon(op)`. The scheduler drains
`complete(false)` once per turn while a task is ready, and calls `complete(true)` when none is
ready and a host operation is outstanding; with no host operation outstanding, no ready task is
still a deadlock. A read returns at most `max` bytes and an empty read is end of file; a write
returns the count the host accepted.

**Abandon rule.** A cancelled or retiring task's outstanding operation is abandoned: the task
leaves its wait, `abandon` tells the driver, and structural cleanup closes the pipe. The driver
owns the buffer until then and drops the completion if it arrives, so no guest memory is ever in
flight.

Production drives completions with `poll(2)` on Unix (`runtime/host/unix.rs`) and a completion
port over overlapped named pipes on Windows (`runtime/host/windows.rs`); timers are the same
contract, so `sleep_ms` parks the task. The simulation driver completes scripted operations
from `SimulationWorld.processes` and `SimulationWorld.network` in virtual time, records each submit and completion as a trace
event, and replays them; a `ScriptedFault` can shorten, fail or delay a completion. The tree
walker has no scheduler and runs a wait to completion on the spot. Closing a child terminates its
process group (`PR_SET_PDEATHSIG` on Linux) or kill-on-close job object (Windows), escalates to a
kill after 500 ms where the platform has the distinction, and reaps descendants.

The same turn asks the driver for a host signal. An interrupt (SIGINT, CTRL_C) cancels the root
and makes it end as `exit(130)` does; a terminate (SIGTERM, CTRL_BREAK) cancels the root. Both
unwind through the root's cleanup like any cancellation, and a delivered signal wakes a blocked
`complete(true)` through the same descriptor set or completion port as a host completion
([host semantics](host-semantics.md#signals)).

Sockets and listeners wake the same host wait as pipes: on Unix their descriptors join the `poll(2)` set
and a connect is a nonblocking connect polled for writability then checked with `SO_ERROR`; on Windows each
socket joins the completion port and uses `WSARecv`, `WSASend`, `AcceptEx` and `ConnectEx`, so a packet is the
only wake. A name cannot be resolved without blocking (getaddrinfo has no asynchronous form), so a short-lived
thread resolves it and wakes the wait, and its answer returns as a completion; `net.connect` then admits every
candidate address, connects with a 30-second limit that is a timer in the wait, and admits the peer. Abandoning
the operation drops the answer and closes the socket, so no handle is ever leaked. See
[ADR-0188](../decisions/0188-net-is-a-namespace-admitted-at-the-resolved-endpoint.md).

## Schedule independence is an M6 decision

The language promises no result under a different schedule. The FIFO scheduler repeats a run
given the same external events, and simulation and replay fix or explore the order from
outside the program. `scope deterministic`, the one surface that promised schedule
independence, left the language under
[ADR-0182](../decisions/0182-scope-deterministic-leaves-the-language.md), which records why and what M6's
design starts from. Future DPOR is another driver strategy.

## What keeps tasks from racing

Data-race freedom for the shipped Core without `Shared` is `specified` as T5. It is not
`argued` or `mechanized`; conformance tests are not a proof
([ADR-0042](../decisions/0042-theory-sequencing.md)).

Value semantics carries this: values crossing task boundaries are semantically
copies, and the current language surface has no shared mutable memory between tasks.
Channels (`Channel<T>`) implement the send ladder from [memory.md](memory.md): a
uniquely-held message **moves** (zero copy, zero atomics, so a freshly built message costs
no copy); an aliased one is shared copy-on-write in today's runtime, and deep-copies in the
multicore design. The two differ only in speed, never in semantics. Closures passed to `spawn`
follow the escaping-capture rules ([spec/05](../spec/05-functions.md)): captures are
values, so a spawned task can never share mutable state by accident.

Every channel message and completed task result must satisfy the structural `Transfer`
bound ([ADR-0132](../decisions/0132-a-resource-may-move-between-tasks-atomically.md));
[spec/11](../spec/11-concurrency.md#crossing-between-tasks) states which values cross by
copy and which by move, and [memory.md](memory.md#cycles) why a moved value's one owner
keeps the language heap acyclic. That is a memory law, not a static deadlock claim. The
all-blocked runtime detector remains the liveness backstop.

## Shared state: actors, then an expert module

Ordinary concurrency is structured tasks, values, moved resources, and actors
([ADR-0135](../decisions/0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md)).
A shared service is an actor: it owns its `var` fields, the runtime serializes its state,
and a call on it is an ordinary colorless call. Direct shared memory, `Shared<T>` with
closure-guarded access beside atomics and synchronization, lives in an explicit expert
module rather than the prelude, so the first shared-state construct a reader meets is the
actor. Actors, the multicore scheduler, and the expert module arrive together at M6, after
the first public preview ([program map](../../ROADMAP.md#program-map), G-093 to G-095);
`actor` and `shared` are reserved landing sites until then.

```wzi no-parse
actor Counter {
    var value = 0

    fn increment() { value += 1 }
    fn current() -> Int { value }
}
```

`Shared<T>` has not shipped. When it does,
[ADR-0032](../decisions/0032-shared-acyclic.md) requires its payload to be acyclic by
type, including any closure or opaque payload that could hide a back-edge, and the same
rule applies to actor state. Wizzy has no weak-reference or cycle-detector fallback; see
[memory.md](memory.md). Identity-rich or cyclic shared structure is a graph domain owned
by one actor ([ADR-0131](../decisions/0131-identity-lives-in-an-owned-graph-domain.md)).

What multicore must establish before it is claimed, recorded so the G-093 gate is judged
against obligations rather than a list of tools: confinement, that a task's mutable
places stay confined to it across migration; promotion, that atomic counts are taken on
only at actor-state and expert-cell construction and never by ordinary values, moved
resources or messages; sharing, that the expert module's cells define atomic update,
rollback or poison with no partial mutation exposed; and memory order, that the park,
steal and resume handoff carries the happens-before edge the non-atomic counts rely on
and the allocator's cross-thread free is delayed accordingly. The argued case for T5 also
needs three runtime rules stated: the memory model of a count update and of the handoff
step, naming each atomic and fence; a migrating task's roots move with it whole; and no task
runs on two threads at once. T5 is then re-argued on that premise ([ADR-0135](../decisions/0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md)),
with DRF-à-la-Mode as a template whose own premises are recorded beside it
([formal.md](formal.md)); until then T5 stays `specified`. These stay distinct throughout:
the single-threaded production scheduler, the schedule determinism it happens to give,
the all-blocked deadlock detector, and the bounded physical cost of teardown under
[ADR-0140](../decisions/0140-teardown-retires-through-bounded-synthetic-turns.md).

## Automatic parallelism: an experiment, not a promise

The dependency graph of a straight-line body (`profile`/`orders`/`friends` all depend
only on `id`) is fully visible to the compiler. Calls that satisfy the full query-safe
predicate may become candidates for reordering after dependency and alias checks; an
empty `uses` projection is not enough. Auto-parallelizing them is a **research
experiment** for after the Foundation Baseline, gated on demonstrated wins in determinism, debuggability,
and real performance. Until then, parallelism is what `spawn` says it is.
