# ADR-0232: An actor serves one call at a time and every call waits for its reply

- Status: accepted
- Date: 2026-12-07
- Meets: [ADR-0135](0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md)'s record that makes the
  first actor compile (row G-094) and its two [decision points](../../ROADMAP.md#decision-points)
- Amends: [ADR-0135](0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md) (no actor detaches;
  constructing actor state promotes nothing), [ADR-0132](0132-a-resource-may-move-between-tasks-atomically.md)
  (a call's handoffs join the model), [ADR-0209](0209-observable-cleanup-is-lexical.md) (an actor handle
  is kept and retires as a channel handle is), the failure-domain table of
  [design/interactions.md](../design/interactions.md#unified-failure-domain-table) (FD-17)

## Problem

ADR-0135 makes the actor the ordinary way to share state and leaves its contract to this record: mailbox
bounds, backpressure, cancellation, supervision, placement, reentrancy and shutdown, plus the roadmap's
questions of what memory an actor owns and whether hot upgrade is in scope. Until they are fixed, G-094's
programs (a cache, a connection manager, a registry, a worker pool, actor-to-actor failure) have no meaning.

## Program

Four sketches, each the design read back as code: [a counter](../../examples/future/actor_counter.wzi),
[a cache whose caller survives its crash](../../examples/future/actor_cache.wzi),
[a worker pool the caller holds](../../examples/future/actor_pool.wzi), and
[an actor holding a resource](../../examples/future/actor_ledger.wzi). The whole surface is in the first:

```wzi no-parse
actor Counter {
    var value = 0
    fn increment() { value += 1 }
    fn current() -> Int { value }
}

let counter = Counter()
scope {
    for _ in 0..1000 { let _ = spawn counter.increment() }
}
print("count: {counter.current()}")      // 1000 on every run
```

## Decision

**An `actor` declares state and the only functions that reach it. Constructing one returns a handle. A
call through the handle waits in the actor's line, runs as a turn of its own, one turn at a time to its
end, and returns the reply; nothing else talks to an actor. The actor retires where its last handle is
released, and a handle never passes into or out of an actor's function.**

1. **Declaration.** `actor Name { item* }` at module level, `pub` allowed on it and on its functions. An
   item is a field, `var name: Type = init` or `let name: Type = init` (the type or the initializer may be
   left out as a binding allows, not both), or a function, `fn f(params) -> T uses E { body }`. An actor has
   no type parameters and conforms to no interface. Inside a function, fields are named bare, as an
   `inout` parameter the function holds: every rule for an `inout` place applies to a `var` field, and a
   `let` field is never assigned, moved or lent `inout`. A field is reachable by no other spelling:
   `counter.value` is `actor-isolation`. A field's type is `Transfer` once actor handles in it count as
   `Data` (`actor-field-type`), so no function value, task, channel or bare capability is state; a
   capability enters as `Delegated<C>` or as a moved exclusive one.
2. **Construction.** `Name(label: value, ...)` supplies each field without an initializer by the struct
   construction rules ([ADR-0050](0050-construction-and-patterns.md)). The arguments are evaluated where
   written, then the initializers in declaration order, each naming the fields before it, all in the
   constructing task; a failure there cleans what was built as any block does and makes no actor. The
   construction's effects are its arguments' and initializers'. It is not a constant expression, and the
   constructor, like an actor's function, is not a function value.
3. **The handle** has the actor's name as its type (`fn page(cache: Cache)`, `List<Worker>`). It is `Copy`
   and nothing else: not `Data`, `Transfer`, `Show`, `Eq`, `Ord` or `Hash`. A binding, field, parameter or
   result of an ordinary function, collection, `spawn` capture or `supervise` capture may hold one.
   Everything that requires `Transfer` refuses it: a channel payload, a task or `supervise` result, and the
   parameters and results of an actor's functions (item 4).
4. **The boundary.** An actor's function takes its parameters by value (`read` or `inout` is
   `actor-parameter-mode`), and each parameter and its result is `Transfer` (`actor-crossing`). `Data`
   crosses by copy and the caller keeps its value; a `Transfer` resource moves. The copy is semantic: in the
   multicore runtime an aliased value deep-copies at the crossing, as at every task crossing, so nothing in
   an actor's state is reachable from another task.
5. **The call.** `h.f(args)`, or `f(h, args)` by UFCS ([spec/05](../spec/05-functions.md)), joins `h`'s
   line, first come first served, and the caller waits. When the actor is idle the head of the line is
   admitted in the same step: the arguments move to a new task, the turn, which runs `f` on the state with
   a fresh guest-call count ([ADR-0137](0137-call-depth-is-a-declared-execution-budget.md)), as a
   `supervise` body does ([ADR-0198](0198-a-supervised-body-is-a-task-and-its-fault-is-a-value.md)). The
   turn is preempted by fuel, may suspend, and may open scopes, which close before it ends. When it
   returns, the state stays with the actor, the reply moves to the caller, and the next caller is admitted.
   Admission adds no scheduler decision: the line's order is the order callers reached it. Inside the
   body a bare `g(args)` of the actor's own function runs inline in the same turn. A call's effects are the
   callee's plus `suspend`; it holds no authority of its own.
6. **One way to call.** Every call waits for its reply. There is no send that returns before the actor
   has served it, so a line holds at most one entry per waiting task and has no bound to tune: a caller
   can never get ahead of the actor, and a slow actor slows its callers.
7. **Not reentrant.** A turn runs to its end, including any wait on another actor, before the next caller
   is admitted, so between two lines of an actor's function its state changes only by those lines.
8. **Lifetime.** An actor lives while any value reaches its handle, counted as a channel handle is, and
   retires where the last one is released, at the lexical point ADR-0209 fixes, in the releasing task:
   its state is cleaned there, fields in reverse order, as the next steps of that task's cleanup sequence,
   and a field holding another actor's last handle retires that actor in turn. A function that may release
   a handle carries the effects of that cleanup. No actor belongs to a scope or detaches. Because a handle
   enters an actor only through its construction, the graph of handles between actors is acyclic: a new
   actor's handles come from its constructor, and a turn holds only handles its state reaches or that it
   built, never one reaching its own actor, which has no `self`. So at the last release no caller waits,
   no turn runs, and no call can wait on an actor whose turn waits on it.
9. **Cancellation.** A caller cancelled in the line leaves it at once, owning its arguments. A caller
   cancelled while its turn runs does not cancel the turn, which would leave half-changed state to the
   next caller: it waits for the turn to end, then owns and cleans the reply as it unwinds, and a fault of
   that turn is suppressed on its cancellation. Only termination cancels a turn; the actor then stops, and
   a later call on it panics, which inside a shielded cleanup is a cleanup failure (FD-09).
10. **Failure** ([ADR-0130](0130-a-bug-kills-a-fault-domain-and-a-supervisor-reports-it.md)). A panic,
    resource limit or component trap in a turn ends the turn by the shielded unwind, which cleans its
    arguments and the state. The actor is failed for good. Its caller, every caller still in the line and
    every later caller raise the actor's fault at their call site, its kind and chain the turn's, as
    `propagate` raises with the site added. Inside `supervise` the call gives `Err(fault)`; no new form is
    needed. Restart is construction: the code holding the handle builds a new actor and replaces the
    handle. FD-02's innermost domain becomes "the innermost enclosing `supervise` or actor turn", and FD-17,
    actor failure, holds these cells.
11. **Deadlock.** When nothing can run, `[R-DEADLOCK]` counts callers in a line or awaiting a reply as
    blocked; an idle actor is no task. Its report carries each blocked root's wait chain through lines,
    turns and the operation at its end. Item 8 makes a cycle of actors calling each other unwritable, so
    every chain ends in a wait that is not an actor's.
12. **Memory, placement, upgrade.** One heap: an actor's state lives in it, reachable only from the actor,
    and is charged to the execution's one budget; there is no per-actor heap or quota. The runtime chooses
    the worker for every turn, and no surface names one. Hot upgrade is out of scope; nothing here rules a
    later generation rollout out, since a caller holds an identity and the runtime admits every call.
13. **Core and the engines.** The machine gains an actor store and `[S-ACTOR]`, `[R-ACTOR-NEW]`,
    `[R-ACTOR-CALL]`, `[R-TURN]`, `[R-REPLY]`, `[R-ACTOR-FAIL]` and `[R-ACTOR-RETIRE]`, with T14
    ([formal/core.md](../formal/core.md#65-actors)). WIR-M gains a construct and a call instruction that
    parks and runs again on resume ([ADR-0230](0230-native-code-is-built-ahead-of-time-and-runs-only-what-it-compiled.md)
    item 9), and the one scheduler holds the actor table for both engines, under a lock covering that state.

## Rejected

- **A send that does not wait** (Erlang `cast`, Pony behaviours, Hewitt's asynchronous message), bounded
  with an admission result or unbounded. Two ways to call, a failure path every sender must handle or a
  mailbox that grows until memory fails, and a message whose failure reaches no one.
- **A numeric capacity on the line** (the plan's K10 form). With every call waiting, no program can
  observe one.
- **Reentrancy at suspension** (Swift). Calls are colorless, so the points where another turn could change
  the state would be invisible, and no reader could trust state between two lines.
- **An actor owned by a `scope`.** It would let handles travel through calls, at the cost of a scope
  around every actor, a cleanup point away from the last use, and a run-time panic for a handle used after
  its scope, which the checker does not follow.
- **Detached actors living until exit.** Cleanup would move to program exit, far from the text.
- **A `Result` from every call.** Every call site changes type for a failure that is a bug: ADR-0130's
  refused catchable panic in another form.
- **Restart in place by the runtime** (OTP supervisors). It needs a policy written on the declaration and
  the constructor's arguments kept for the next incarnation, which a moved resource cannot be.
- **A task looping on its mailbox** (Kotlin's `actor` builder, the plan's shape). An idle actor would be a
  blocked task the deadlock verdict must excuse, owned by no scope.
- **The turn on the caller's task.** The caller's cancellation would cut a turn in half, and a deep turn
  would spend the caller's call budget.
- **`self` and methods.** A turn holding its own handle could call itself through the line, which is the
  one cycle item 8 rules out.

## Interactions

- **Memory:** item 12. Actor state is task-local under ADR-0135's obligations; constructing it promotes
  nothing. A handle's count is an identity count, atomic under G-093 and exact, so retirement stays lexical.
- **Effects:** items 2, 5 and 8. `actor-isolation`, `actor-field-type`, `actor-parameter-mode` and
  `actor-crossing` are checker refusals.
- **Authority:** an actor holds only what its constructor received, visible to `wzi capabilities` there.
- **Concurrency:** G-092's four-state model gains five handoffs, each with one owner at every step: call
  arguments (caller in the line, then the turn at admission); the reply (turn, then caller at the reply);
  the state at construction (constructing task, then the actor); the state at each turn (actor, then the
  turn's `inout` take, then the actor at write-back, or the turn's unwind on failure); the state at
  retirement (actor, then the releasing task's plan). Interruptions: cancellation in the line or during a
  turn (item 9), failure of the turn (item 10), refused admission (the caller keeps its arguments, the
  actor its state), termination, and a deadlock that leaves a turn blocked, T11's exception.
- **Tooling:** `wzi explain-memory` shows each crossing; G-097's views show lines, turns and fault chains.
- **Native and component boundaries:** a native resource enters only with `Transfer` from its binding
  contract; a component is never state.
- **Self-hosting:** the compiler uses no actor. The frontend lands where ADR-0225 item 3 places a language
  change, in both compilers; the runtime is substrate.

## Migration status

M6, pre-baseline ([ADR-0126](0126-stability-is-earned-in-stages.md)). `actor` is a claimed word nothing
compiles with, so giving it meaning is [ADR-0122](0122-the-freeze-covers-what-compiles.md)'s third case and
needs no epoch. The change that makes the parser accept it moves `actor` to the spent row of
[ADR-0056](0056-reserved-ledger.md) and the sketches into the corpus.

## Acceptance

G-094's programs (cache, connection manager, registry of values, worker pool, actor-to-actor failure), each
with a twin ending abnormally (a panic in a turn, a caller cancelled in the line and during a turn,
termination), under FIFO, PCT and virtual workers, replayed, and judged by the Core machine; one refused
program per checker refusal; G-092's model exhaustive over the five handoffs; the actor benchmark with
p99 and p99.9 per call as information ([ADR-0176](0176-performance-numbers-are-information-not-doors.md)).

## Rationale

The prior art, and what each gave:

- **Hewitt (1973) and Agha (1986)**: encapsulated state, one message at a time, creation of actors.
  Refused: asynchronous send as the primitive, and addresses passed in messages, which makes the topology
  dynamic and lifetime a collector's job.
- **Erlang/OTP `gen_server`**: `call`, the reply as the result, and "let it crash" with a fresh state from
  `init`. Refused: `cast` and the unbounded mailbox that is OTP's classic overload failure, and restart
  strategies run by supervision trees, replaced by `supervise` and construction in the holder's code.
- **Swift actors (SE-0306)**: isolation checked by the compiler, with `Sendable` at the boundary, here
  `Transfer`. Refused: reentrancy at every `await`, whose interleaving hazard SE-0306 itself describes (a
  fact checked before an `await` no longer true after it); Wizzy's calls would not even mark the point.
- **Pony**: the actor reference as an identity that permits only calls (`tag`). Refused: reference
  capabilities, which buy zero-copy sharing for six modes in every type; Wizzy pays a visible copy instead.
- **Orleans and Akka**: Orleans grains run turns non-reentrant by default, taken. Refused: virtual actors
  that never die and location transparency (one process, lexical lifetime), and Akka's `ask` with timeout.
- **E**: eventual sends and promise pipelining never block and hide latency. Refused: promises are a second
  way to call and a second color; overlapping calls is `spawn`.
- **Kotlin's actor on a channel**: shows the boilerplate (message classes, reply channels) that a
  declaration removes, and Kotlin left it obsolete.

What Wizzy gives up: throughput under fan-in, since a hot actor serves one turn at a time (hold several, as
the pool does); pipelining, since every call is a round trip (overlap with `spawn`); and self-registration,
since no registry of actors can be filled at run time. Each loss has a remedy the text shows; the gain is
that state means what its lines say, cleanup happens where the text shows, and there is one way to call.
The sources are cited from prior knowledge and were not re-read for this record.

## Revisit if

- A program needs a handle passed through a call, such as workers joining a registry at run time.
- A measured program needs a forwarding actor to serve in parallel, which only marked reentrancy gives.
- A program needs a call that does not wait, such as a log sink on a latency-measured path.
- Deep copies at the boundary dominate an actor workload's cost.
- A long-lived service must replace actor code while it runs.
