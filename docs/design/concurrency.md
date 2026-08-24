# Design: Concurrency — Colorless, Structured, Race-Free

Decision: [ADR-0005](../decisions/0005-colorless-concurrency.md). Lands v0.2 (tasks) and
v0.3 (actors, `Shared<T>`).

## No function coloring

There is no `async` keyword, no `await`, and no async function type. **Any function may
suspend** (network, disk, sleep, channel receive); the runtime schedules green threads
Go/BEAM-style — hundreds of thousands of them are cheap. The compiler still knows exactly
which functions can suspend: suspension is the inferred `suspend` effect, surfaced in
signatures by the Dial-3 machinery ([effects.md](effects.md)) — machines get the
information, humans skip the ceremony and the viral refactors.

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
- A panic in a child cancels its siblings and re-panics at the scope. A `try`-style
  failing task returns its `Result` through `join()` like any value.
- Detaching (rare, explicit) is a stdlib call that requires a capability — an escaped
  background task is an authority, not a default.

## Data-race freedom is structural

Value semantics does the heavy lifting: values crossing task boundaries are copies (or
compiler-proven-unique moves — an optimization, never a semantic). There is no shared
mutable memory to race on. Channels (`Channel<T>`, v0.2) deep-copy sends to start;
the memory engine's atomic-promotion optimization replaces copies where benchmarks say so
([memory.md](memory.md)) without changing meaning.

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

Cycle risk (a `Shared` reachable from itself through a closure) is the one leak path in
the memory design — see [memory.md](memory.md) for weak refs + the debug cycle detector.

## Automatic parallelism: an experiment, not a promise

The dependency graph of a straight-line body (`profile`/`orders`/`friends` all depend
only on `id`) is fully visible to the compiler, and pure calls are provably reorderable —
auto-parallelizing them is a **research experiment** for after v0.3, gated on
demonstrated wins in determinism, debuggability, and real performance. Until then,
parallelism is what `spawn` says it is.
