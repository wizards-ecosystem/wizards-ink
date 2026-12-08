# ADR-0135: Ordinary concurrency is tasks, values, moves, and actors

- Status: accepted
- Amended by: [ADR-0232](0232-an-actor-serves-one-call-at-a-time-and-every-call-waits-for-its-reply.md) (an actor's lifetime is lexical, so no actor detaches, and constructing its state promotes nothing), [ADR-0182](0182-scope-deterministic-leaves-the-language.md) (no `scope deterministic` exists for an order-dependent program to ask with; G-093 owns that decision)
- Date: 2026-09-04
- Amends: [ADR-0005](0005-colorless-concurrency.md) (the sentence "Actors arrive later
  (v0.3) for isolated shared state, not as the primary abstraction")
- Amends: [ADR-0032](0032-shared-acyclic.md) (the position of `Shared<T>` in the surface;
  its acyclicity rule is untouched)
- Amends: [design/concurrency.md](../design/concurrency.md) (line 10 and the section
  "Shared state, when you really mean it")
- Amends: [design/memory.md](../design/memory.md) (the scope of the confinement contract:
  what it must hold under, and which constructions promote)
- Extends: [ADR-0132](0132-a-resource-may-move-between-tasks-atomically.md)

## Problem

Owner decision D15 in [the godfile](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/archive/godfile-2026-09-03.md) reads: "Ordinary
concurrency is structured tasks + values + moved resources + actors; multicore and
synchronization power live behind that model." Constitution item 7 fixes the first half
(structured, colorless, suspension inferred) and item 8 the second: "Programmers spawn
structured work, pass values, move exclusive resources, and use actors for shared services.
OS threads, locks, fences, work stealing, and atomic RC are runtime or expert-library
concerns." Three ledger items carry it: G-093 (multicore scheduling behind the green-task
model), G-094 (actors as the normal shared-service abstraction), and G-095 (direct shared
memory in an expert library).

The current law agrees with the first half and disagrees with the second in three places.

1. [ADR-0005](0005-colorless-concurrency.md) line 21: "Actors arrive later (v0.3) for
   isolated shared state, not as the primary abstraction." Under D15 an actor *is* the
   primary abstraction for shared state, and it does not arrive in v0.3.
2. [ADR-0032](0032-shared-acyclic.md) decides `Shared<T>`'s payload rule and, by placing
   the cell in the ordinary prelude beside actors, makes a closure-guarded lock the first
   shared-state construct a reader meets. [design/concurrency.md](../design/concurrency.md)
   line 10 says "actors and `Shared<T>` are later work", and its section "Shared state,
   when you really mean it" opens with "Two explicit constructs, v0.3", presenting the two
   as peers.
3. [design/memory.md](../design/memory.md) states the confinement contract for
   work-stealing migration and says "only `Shared<T>`/actor construction atomically
   promotes an object graph", while [STATUS.md](../../STATUS.md) records that the
   production scheduler runs on one host thread. The contract is written; nothing holds
   it, and no record says when something must.

The collision matters because the concurrency model is what a beginner learns first and
what a backend service needs most. A model whose entry point is a lock teaches the
shared-memory discipline Wizzy exists to make unnecessary. A model that stays on one core
cannot carry the services constitution item 3 names as the proving ground. Both are
identity-level facts under item 8, and no current record decides them.

## Program

- [examples/future/actor_counter.wzi](../../examples/future/actor_counter.wzi): a `Counter` actor,
  a thousand spawned `increment()` calls inside one `scope`, and one `current()` read
  that must answer 1000 on every run. This is the whole ordinary model in one program:
  structured spawn, a colorless call, state the runtime serializes.
- [examples/future/shared_state.wzi](../../examples/future/shared_state.wzi): the
  `Shared<Settings>` sketch with `read` and `update` closures. It stays an accepted
  program and it moves: under this record it is the advanced module's program, not the
  prelude's.
- [STATUS.md](../../STATUS.md), the concurrency row: "One host thread; no shared mutable
  state; VM only." That is the fact this record schedules the end of.
- [design/memory.md](../design/memory.md), benchmark gate row 3: green-thread fan-out with
  deep copy measured against atomic promotion to find the crossover. The row is the cost
  model actors and the advanced module are priced against.

```wzi no-parse
actor Cache {
    var entries: Map<String, Bytes> = {}

    fn get(key: String) -> Option<Bytes> { entries.get(key) }
    fn put(key: String, value: Bytes) { entries[key] = value }
}

fn serve(cache: Cache, req: Request) -> Response uses net {
    match cache.get(req.path) {        // an ordinary call; the actor serializes it
        Some(body) => Response.ok(body),
        None => {
            let body = fetch(req.path)
            cache.put(req.path, body)
            Response.ok(body)
        }
    }
}
```

## Decision

**Ordinary concurrency is structured tasks, values, moved resources, and actors; every
other form of sharing is an expert concern behind that model.** A task is spawned inside a
`scope` and never outlives it ([ADR-0005](0005-colorless-concurrency.md)); ordinary data
crosses a task boundary as a value; an eligible resource or exclusive capability crosses
it as an atomic move
([ADR-0132](0132-a-resource-may-move-between-tasks-atomically.md)); a shared service is
an actor. Actor state is isolated and serialized by the runtime, a call on an actor is an
ordinary-looking colorless call, and mailbox bounds, backpressure, cancellation,
supervision, placement, reentrancy, and shutdown are specified at delivery, in the record
that makes the first actor compile. Production tasks use all available cores through work
stealing or an equivalent scheduler behind the green-task model: task-local mutable data
stays confined to its task, migration establishes the required happens-before edge, and
cross-thread allocation and free are supported. Closure-guarded shared cells, atomics, and
synchronization live in an explicit advanced module, not the prelude; there, access cannot
escape the guarding closure, suspension while holding access is rejected, nested-lock
policy is explicit, and an update either commits atomically, rolls back from a private
value, or poisons the cell, so partial shared mutation is never exposed. `Shared<T>` keeps
[ADR-0032](0032-shared-acyclic.md)'s payload rule and loses its place in the ordinary
surface. Actors, the multicore scheduler, and the advanced module arrive together at M6,
after the first public preview.

T5 data-race freedom ([formal/core.md](../formal/core.md#8-stated-propositions)) is
`specified` for the shipped Core without `Shared`, and its statement does not change
under this record: two tasks never own access to the same mutable guest place. Its
premise changes. Today a task's places are confined because one host thread runs every
task; under migration they are confined because the scheduler's park, steal, and resume
handoff carries the happens-before edge. The proposition must therefore be re-argued
under task migration before multicore is claimed, and the G-093 gate requires it
`argued` on that premise, with the non-atomic count premises stated beside it. Until
then the class stays `specified`, and no public wording moves ahead of it.

## Rejected

- **OS threads and locks as the first lesson.** The shared-memory model a beginner must
  learn before spawning work: threads, a mutex, the discipline of holding it briefly, the
  bug when it is held across a suspension. Every one of those is the cost item 8 refuses
  to make ordinary programmers carry. The model also has no answer to cancellation or
  structured lifetime, both of which [ADR-0005](0005-colorless-concurrency.md) already
  made non-negotiable.
- **Single-threaded forever.** A FIFO scheduler on one host thread is reproducible and
  simple, and it is what ships today. It cannot carry a backend service: constitution
  item 3 names durable backend systems as the proving ground, and a service that uses one
  of a machine's cores fails that ground on arrival. The reproducibility the single
  thread buys is retained where it was ever promised, inside `scope deterministic` and
  under simulation and replay, neither of which depends on the production scheduler's
  thread count.
- **`Shared<T>` in the prelude beside actors.** The ADR-0032 position, kept as a peer
  construct. Two mechanisms for one job, shared state, and the simpler-looking one is a
  lock in closure clothing: it invites holding access across a suspension, it composes
  with nothing, and it would be the construct a reader reaches for first because it needs
  no new keyword. One mechanism per job puts the ordinary need on the actor and the
  expert need behind an import that says so.

## Interactions

- **Memory.** The confinement contract in [design/memory.md](../design/memory.md) is
  unchanged in content and changed in scope: it is now the obligation the production
  scheduler must hold, verified by the TSan migration stress that document already
  names. Atomic promotion happens at actor-state construction and at advanced-module cell
  construction; ordinary values, moved resources, and channel messages never promote.
  Cross-thread free requires the delayed-free allocator the same document specifies.
  The acyclicity rule of [ADR-0032](0032-shared-acyclic.md) applies to actor state and to
  every advanced-module cell exactly as it applied to `Shared<T>`; graph-shaped shared
  state is a graph domain ([ADR-0131](0131-identity-lives-in-an-owned-graph-domain.md))
  owned by one actor, not a cyclic shared heap.
- **Effects.** A call on an actor carries the callee's effects plus `suspend`, inferred as
  every suspension is ([ADR-0078](0078-contracts-use-clauses-not-closed-syntax.md)). The
  effect an advanced-module cell exercises is fixed by its delivering record; whatever it
  is, it appears in every signature that touches the cell, so shared memory is never
  invisible in a summary.
- **Authority.** An actor holds only the capabilities its constructor was handed; a
  capability moves into an actor under
  [ADR-0132](0132-a-resource-may-move-between-tasks-atomically.md) and is not
  duplicated by the mailbox. Detaching an actor from its scope is an authority, as
  detaching a task already is.
- **Concurrency.** Actors are excluded from `scope deterministic`, as
  [design/concurrency.md](../design/concurrency.md) already excludes them. A failing
  actor is a fault domain under
  [ADR-0130](0130-a-bug-kills-a-fault-domain-and-a-supervisor-reports-it.md); the
  actor-to-actor failure cases in the acceptance gate are that record's supervision
  policies exercised through a mailbox. A handoff into a mailbox is cancellation-atomic
  under G-092.
- **Tooling.** The reserved-word diagnostics for `actor` and `shared` in
  [parser.rs](../../crates/wizc/src/syntax/parser.rs) name this record and the milestone
  it delivers at, pinned by
  `overloads.rs`; simulation and replay cover
  multicore schedules through the one runtime driver
  ([ADR-0083](0083-one-runtime-driver.md)), so a multicore trace replays on one thread.
- **Native and component boundaries.** A native call runs dirty and is not a
  cancellation point, unchanged from today; a native resource moves into an actor like
  any other. A component ([ADR-0128](0128-there-are-two-foreign-boundaries.md)) is a
  separate heap and never an actor's state.
- **Self-hosting.** `none` at the baseline: the self-hosted compiler
  ([ADR-0127](0127-self-hosting-closes-the-compiler-not-the-runtime.md)) is written in
  the language that ships before M6 and uses tasks, values, and moves only. The scheduler
  is substrate that record allows to stay foreign.

## Migration status

M6, after the first public preview, before 1.0
([ADR-0126](0126-stability-is-earned-in-stages.md)). Not a preview blocker: the preview
ships the single-threaded scheduler and says so in [STATUS.md](../../STATUS.md). A project
pinned to the preview level experiences nothing: `actor` and `shared` are reserved forms
under [ADR-0122](0122-the-freeze-covers-what-compiles.md) that no program compiles with,
`Shared<T>` has never shipped, and the scheduler's thread count is a property of the
runtime, not of any program's meaning. Moving `Shared<T>` out of the prelude needs no
migration epoch ([ADR-0104](0104-unreleased-semantics-need-no-migration-epoch.md)). The
one observable change at M6 is that output ordering a program never asked for stops
being reproducible on the production scheduler; a program that needs the order asks for
it with `scope deterministic`, which is the only place it was ever promised.

## Acceptance

Research gate: TSan stress under forced migration, scheduler model tests, fairness and
latency bounds, cancellation under migration, and the non-atomic RC proof premises
(G-093, M6); the cache, connection manager, registry, worker pool, and actor-to-actor
failure cases under multicore simulation and replay (G-094, M6). The advanced module's
counters, read-mostly index, high-contention cache, native integration, and deadlock and
poison diagnostics (G-095, M6) close the slice. Each gate has a row in
[ROADMAP.md](../../ROADMAP.md) under the M6 section.

## Rationale

The ordinary model is chosen because it is the one whose safety argument is already
written. Values cross as copies, so there is nothing to race on; a move has one owner, so
the acyclicity argument survives ([ADR-0132](0132-a-resource-may-move-between-tasks-atomically.md));
an actor serializes its own state, so a call on it needs no lock the caller can see. Every
piece of that is either shipped or one record away, and none of it asks a programmer to
learn the memory model first. Erlang and Pony show the actor form scaling to the services
this language targets; Go shows that colorless green tasks over a work-stealing scheduler
are what production wants ([research/runtime.md](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/runtime.md)); Swift's actors
show that ordinary-looking calls on isolated state are teachable. The expert module is
where the rest goes because real programs do need a counter or a read-mostly index that a
mailbox round trip makes too slow, and refusing them outright would send those programs to
native code with no law at all.

The schedule follows the evidence. The memory engine was specified for migration from the
start ([research/memory.md](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/memory.md)), which is why the confinement contract
and the delayed-free allocator are already in the design; what is missing is the scheduler
that exercises them and the proofs that hold under it. Neither belongs before the preview,
because the preview's job is a stable foundation and self-hosting, and a multicore
scheduler is the one component whose bugs are least visible on the corpus and most
visible in production. The single thread stays until the gate above is green, and STATUS
says so for as long as that is true.

## Revisit if

Green-thread confinement cannot be preserved under work stealing: the TSan migration
suite finds a race the park, steal, and resume handoff does not close, or the non-atomic
count premises cannot be argued on that handoff. That evidence reopens the memory model in
[design/memory.md](../design/memory.md) and [ADR-0010](0010-memory-optimized-rc.md), not
this record: the ordinary surface stays tasks, values, moves, and actors whichever way the
engine answers.
