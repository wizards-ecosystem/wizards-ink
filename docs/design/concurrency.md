# Design: Concurrency — Colorless and Structured

Decision: [ADR-0005](../decisions/0005-colorless-concurrency.md), amended by
[ADR-0018](../decisions/0018-research-pass-refinements.md) after the research pass
([research/runtime.md](../research/runtime.md)) and by
[ADR-0071](../decisions/0071-identity-payloads-require-data.md). Tasks **shipped in
v0.2** — the normative surface is [spec/11](../spec/11-concurrency.md); actors and
`Shared<T>` are v0.3.

## No function coloring

There is no `async` keyword, no `await`, and no async function type. **Any function may
suspend** (network, disk, sleep, channel receive); the runtime schedules green threads
Go/BEAM-style — hundreds of thousands of them are cheap. The accepted design gives the
compiler an inferred internal `suspend` fact ([effects.md](effects.md)) that never appears
in `uses` clauses. The current compiler does not yet track it, and the proposed
`@nosuspend` consumer conflicts with the later permanent closure of `@`; the syntax-lock
handoff requires explicit supersession before either surface or tracking lands.

## Preemption: fuel, not signals

Scheduling is **fuel-based, BEAM-style**: every green thread gets a budget of reduction
units (≈4000 to start), decremented and checked at **call entries and loop back-edges**;
exhaustion yields to the scheduler. Straight-line code between back-edges is finite, so
latency is bounded without per-instruction cost — and *every* Wizzy loop is preemptible,
with no Go-style async-signal machinery. Builtins declare a cost; FFI calls run "dirty"
on native stacks (unpreemptible, counted against a dirty budget, BEAM's answer). The
v0.1 tree-walker implements the same counter at the same points so scheduling-visible
behavior never changes between backends.

## Structured tasks: `spawn` + `scope`

```wzi
fn dashboard(id: Int) -> Page uses net {
    scope {
        let profile = spawn fetch_profile(id)
        let orders = spawn fetch_orders(id)
        let friends = spawn fetch_friends(id)
        render(profile.join(), orders.join(), friends.join())
    }
}
```

- `spawn expr` starts the expression on a new green thread and returns a
  `Task<T>`; `task.join()` suspends until the value is ready.
- `scope { }` is the structure: **no task outlives its scope**. Leaving the scope —
  normally, by early return, or by panic — first guarantees every child task has
  completed, failed, or been cancelled. Leaks are impossible by construction.
- A `try`-style failing task returns its `Result` through `join()` like any value.
- Detaching (rare, explicit) is a stdlib call that requires a capability — an escaped
  background task is an authority, not a default.

### Failure and cancellation semantics (Trio's, made exact)

- **First unhandled child failure** cancels all siblings, the scope waits for *every*
  child to finish, then: one non-cancelled error re-raises; several aggregate into an
  `ErrorGroup` ordered by **spawn order** (deterministic — completion order is racy).
  `Cancelled` results of siblings are swallowed by the scope that cancelled them.
- **Cancellation is level-triggered**, delivered at every suspension point *and* every
  fuel check — so even a pure spinning loop is cancellable (the trap Swift and Kotlin
  cannot escape). Once a scope is cancelled, every subsequent checkpoint re-delivers
  until it exits. User code may observe cancellation (for cleanup) but cannot discard
  it: it propagates on scope exit unless the cancelling scope is the one exiting.
- **Cleanup is shielded**: on cancellation, a task's cleanup (resource close,
  `defer`-style teardown) runs in deterministic reverse-declaration order inside a
  cancellation-shielded region with its own fuel — a cancelled task can still flush and
  close; a nested timeout may bound it.
- **Channel handoff is atomic**: a send/receive interrupted by cancellation either fully
  transfers the message or leaves it with the sender — cancellation can never corrupt a
  channel.
- FFI calls are not cancellation points; a task blocked in FFI sees cancellation on
  return.

### What v0.2 actually implements, and what it does not

The scheduler is **single-threaded with a FIFO ready queue**, which makes every
interleaving deterministic — concurrent programs have golden output, and the differential
gate can hold the VM to it. Three consequences follow, and they are consequences rather
than compromises:

- **`ErrorGroup` is unreachable, so it does not exist yet.** Cancellation of siblings is
  instantaneous (nothing else is running to fail in the meantime), so a scope can only
  ever hold one failure. The aggregation rule stays written down here for the day a
  multi-threaded scheduler makes two simultaneous failures possible.
- **Cancellation is not observable and cleanup is not shielded.** A cancelled task is
  dropped where it stands. Resource types now exist, but shielded cleanup still needs the
  deferred re-entrant unwind/cleanup machinery shared with panic and process exit.
- **The VM host-stack edge is closed.** `xs.map(f)` used to run `f` on Rust's stack, so an
  `f` that blocked could not be parked. `map` and `filter` are Wizzy source in the
  prelude now — on `List` and on `Option`, one name resolved on its first parameter
  ([ADR-0037](../decisions/0037-surface-forks.md) §2) — so their callbacks run on the
  Wizzy stack, park like anything else, and their effect rows fall out of ordinary
  inference with nothing written. **No builtin calls back into Wizzy.** Constant
  initializers also use ordinary VM data frames; they remain scheduler-atomic without a
  nested host run. The tree-walker evaluates their checked dependency plan iteratively.

The internally tracked `suspend` effect is likewise not built: nothing consumes it yet.
ADR-0018's proposed `@nosuspend` conflicts with ADR-0056's permanent closure of `@`; the
syntax-lock handoff requires an explicit supersession before any suspension contract or
surface lands.

## What keeps tasks from racing

The design intends data-race freedom to be structural, and that is **not yet
`specified`**: the calculus such a theorem would be stated in is not written, so nothing
below has been proven and no document may say otherwise
([ADR-0042](../decisions/0042-theory-sequencing.md)).

Value semantics does the heavy lifting: values crossing task boundaries are semantically
copies. There is no shared mutable memory to race on. Channels (`Channel<T>`, v0.2)
implement the send ladder from [memory.md](memory.md): a uniquely-held message **moves**
(zero copy, zero atomics — the common freshly-built-message case is free); an aliased
one deep-copies. Never a semantic difference, only speed. Closures passed to `spawn`
follow the escaping-capture rules ([spec/05](../spec/05-functions.md)): captures are
values, so a spawned task can never share mutable state by accident.

Every channel message and completed task result must satisfy the structural `Data` bound
([ADR-0071](../decisions/0071-identity-payloads-require-data.md)). Functions, task and
channel handles, resources, and values containing them cannot cross those identity-owned
boundaries. This keeps the reference-counted language heap acyclic; it is a memory law,
not a static deadlock claim. The all-blocked runtime detector remains the liveness
backstop.

## Shared state, when you really mean it

Two explicit constructs, v0.3:

- **`Shared<T>`** — a reference-semantic cell with synchronized access
  (`shared.read(fn(v) {...})` / `shared.update(fn(v: inout T) {...})`). Using one adds
  the `state` effect, so shared mutation is visible in every signature that touches it.
- **Actors** — for state with behavior: an actor owns its `var` fields; methods run one
  at a time on the actor's own green thread; calls are messages.

```wzi
actor Counter {
    var value = 0

    fn increment() { value += 1 }
    fn current() -> Int { value }
}
```

`Shared` has not shipped. Before it does, ADR-0032 requires its payload to be acyclic by
type, including any closure or opaque payload that could hide a back-edge. Wizzy has no
weak-reference or cycle-detector fallback; see [memory.md](memory.md).

## Automatic parallelism: an experiment, not a promise

The dependency graph of a straight-line body (`profile`/`orders`/`friends` all depend
only on `id`) is fully visible to the compiler, and pure calls are provably reorderable —
auto-parallelizing them is a **research experiment** for after v0.3, gated on
demonstrated wins in determinism, debuggability, and real performance. Until then,
parallelism is what `spawn` says it is.
