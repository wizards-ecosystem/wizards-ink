# ADR-0031: Channel Endpoints Are Resources

- Status: accepted in §4; endpoint-resource surface and static liveness claims
  superseded by [ADR-0071](0071-identity-payloads-require-data.md); deterministic-scope
  grammar and discipline amended by [ADR-0083](0083-one-runtime-driver.md); aggregate
  resource prohibitions superseded by [ADR-0082](0082-linearity-is-structural.md)
- Superseded in part by: [ADR-0182](0182-scope-deterministic-leaves-the-language.md) (§4: the deterministic scope left the language)
- Date: 2026-08-24
- Extends: [ADR-0005](0005-colorless-concurrency.md), [ADR-0015](0015-object-model.md) §resources

> The endpoint-resource surface and transfer analysis below did not ship. ADR-0071 keeps
> the specified shared `Channel<T>` surface, closes identity cycles with `Data`, and
> retains runtime all-blocked detection without a static deadlock-freedom claim.

## Problem

Structured concurrency guarantees no task outlives its scope. It does not stop two tasks
waiting on each other forever, or a task blocking on a channel nobody will ever send to.
A 2024 field study of Kotlin coroutines found shipped structured concurrency still
deadlocking, leaking and mishandling cancellation in the wild — the classes it does not
remove.

There is a mechanized result that removes both at once: **deadlock and leak freedom fall
out of linearity alone when the thread/channel connectivity graph stays acyclic**
(LinearActris, POPL 2024, Coq/Iris; connectivity graphs, POPL 2022 — `cited`, and
theirs). Wizzy meets two of its three preconditions already — per-green-thread heap confinement removes
shared-memory back-edges, and scopes give a tree of lifetimes.

The third precondition is that each endpoint has one owner. `Channel<T>` is currently an
ordinary shared value, so it does not hold.

## Decision

**A channel endpoint is a `resource`. The linearity that files already have is the
linearity the theorem needs.**

```wzi
scope {
    let (tx, rx) = channel<Int>(64)
    for sender in tx.split(64) {
        spawn produce(sender)        // each task owns exactly one endpoint
    }
    for i in 0..64 {
        total += rx.receive() ?? 0
    }
}
```

- `channel<T>(capacity)` returns a **sender and a receiver**, each a `resource`
  ([spec/12](../spec/12-resources.md)): non-copyable, moved on use, closed at every
  non-local exit, and **a scope may not end holding one**.
- `tx.split(n)` consumes a sender and produces `n` of them. Fan-in is written by naming
  its topology.
- **No new mechanism.** Move-on-use, use-after-move with a note at the move, must-consume,
  branch agreement, cleanup on `return` / failing `try` / `break` / `continue` — all of
  it exists and is tested. An endpoint is a resource in exactly the sense a file handle
  is.

**Three guarantees follow, and two of them are firsts.**

**1. Leak freedom, immediately.** "A scope may not end holding a live endpoint" *is* leak
freedom. It is a compile error today, from machinery that already ships.

**2. Deadlock freedom in the default fragment.** The endpoint-transfer rule keeps the
thread/channel connectivity graph acyclic: an endpoint may be moved into a task the
current scope spawns, or returned to its scope, but not into a task that already holds
one this task can reach. The rule is surfaced as a diagnostic naming the two tasks and
the two endpoints that would close the loop — never as an annotation. Wizzy's own
deadlock freedom is **not yet `specified`**: the rule is implemented and the theorem is
a statement about a calculus that is not written ([ADR-0042](0042-theory-sequencing.md)).
**A 2026-08 search found no industrial-style language shipping machine-checked deadlock
freedom** ([review](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/archive/review-2026-08-24.md) — a search, not a proof of absence).

**3. Nursery semantics, mechanized.** Quiescence on scope exit, error-group determinism,
cancellation-safety of shielded cleanup — **not yet `specified`**, and no theorem gates a
release ([ADR-0042](0042-theory-sequencing.md)). **A 2026-08 search found no formal semantics or
mechanized theorem for Trio-style nurseries** ([review](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/archive/review-2026-08-24.md) — a
search, not a proof of absence). If that holds, Wizzy's scope theorem stated maximally is
the first account of structured concurrency itself; if it does not, the theorem is worth
the same and the claim around it is smaller.

**4. `deterministic` scopes are opt-in.** A scope declared `deterministic` may not use
`time`, `random`, `Shared` or `select`, and its channels are single-consumer and
blocking. That is Kahn's 1974 discipline, enforced by the `uses` machinery that already
exists — a capability predicate, not a new analysis. It buys *results independent of
scheduling*, which is what makes replay and property testing meaningful
([ADR-0030](0030-deterministic-simulation.md)). Opt-in, because the subset excludes
`select` and `Shared`.

## What the runtime detector becomes

[design/concurrency.md](../design/concurrency.md)'s whole-program detector — *every task
is blocked: the program cannot make progress* — stays, as the backstop for what the
theorem excludes: `Shared<T>`, and components ([ADR-0026](0026-interop-components.md)).

A separate per-channel leak detector is **not needed**, and that is the clearest evidence
the design is right. Under linearity, a channel whose senders are all consumed is closed,
so `receive` reads `None` rather than blocking forever. The leak is prevented rather than
detected — where Go, having no linearity to work with, ships a GC-based detector and
found 252 leaks in one production service after the fact.

## Why the split call is not ceremony

Fan-in under shared channels writes `spawn work(id, ch)` and leaves the connectivity
graph implicit — recoverable only by whole-program analysis, and not at all once a
channel is stored in a structure. `tx.split(64)` writes the graph down. The extra call is
**load-bearing information**, and it is what makes acyclicity checkable at all.

The residue — genuine rings, bidirectional pairs — is recorded as researched: priority
annotations in current theory (APCP, LMCS 2024; FORTE 2026) are the route if a real
program needs one. Nothing in the corpus does.

## Consequences

- `Channel<T>` splits into `Sender<T>` and `Receiver<T>`, both resources. This is a
  breaking change to [spec/11](../spec/11-concurrency.md) and to
  `examples/v0.2/concurrency.wzi`.
- A resource may not sit inside a `List`, `Map`, tuple, struct, closure capture, `Task`
  or `Channel` ([ADR-0025](0025-resource-cleanup.md)) — so an endpoint cannot either,
  which is precisely the restriction that keeps the graph analyzable.
- `close` on an endpoint is the resource `close`, so channel closing stops being a
  special operation and becomes the general one.
- `Shared<T>` is outside all three guarantees, consistently with
  [ADR-0032](0032-shared-acyclic.md) and with `deterministic` scopes.
- The endpoint-transfer rule is new checking work, and it is the only genuinely new
  analysis in this ADR.

## Revisit if

A real program needs a cyclic topology and the priority-annotation route is the answer —
recorded, researched, and not built until a program that should work does not.
