# ADR-0071: Identity-Owned Payloads Require `Data`

- Status: accepted
- Amended by: [ADR-0175](0175-five-cuts-give-each-job-one-spelling.md) (`Data` is the property checked, not a bound a program writes)
- Date: 2026-08-26
- Supersedes: [ADR-0031](0031-liveness.md)'s channel-endpoint decision and static
  deadlock/leak claims
- Amends: [ADR-0024](0024-derived-traits.md),
  [ADR-0027](0027-serialization.md), [ADR-0032](0032-shared-acyclic.md), and
  [ADR-0037](0037-surface-forks.md) §1
- Amended by: [ADR-0082](0082-linearity-is-structural.md), which propagates resource
  linearity structurally while retaining `Data` at identity-owned payloads
- Superseded in part by: [ADR-0132](0132-a-resource-may-move-between-tasks-atomically.md) (the Data-only crossing for `Transfer`-eligible resources
  and exclusive capabilities) and [ADR-0131](0131-identity-lives-in-an-owned-graph-domain.md) (the Revisit-if: an identity graph goes to an
  owned graph domain, not a region)

## Problem

Wizzy's memory model depends on reference-counted heap identities forming a DAG. Ordinary
values cannot contain themselves, but the shipped concurrency surface introduced two
identity-owned stores: a channel owns its queued messages, and a completed task owns its
result. Either can hide a back-edge.

```wzi
scope {
    let ch: Channel<fn() -> Int> = channel(1)
    ch.send(fn() -> Int {
        ch.close()
        1
    })
}
```

After the send, the channel owns a closure that owns the same channel. A nominal wrapper
can hide the same edge, and a task handle can be routed back into that task's eventual
result through a channel. Iterative destruction prevents a host-stack overflow when a
DAG is deep; it cannot collect an RC cycle.

[ADR-0031](0031-liveness.md) proposed linear `Sender<T>` and `Receiver<T>` resources plus
an endpoint-transfer analysis. That surface and analysis did not ship. The implemented
and specified v0.2 surface is one shared `Channel<T>`, including lists of channels and
fan-out by copying a handle. Resource endpoints would also address channel topology,
not the completed-task result edge. Treating the unimplemented decision as protection
would leave the memory theorem false in running programs.

## Decision

**Every value that can be installed behind an already-published language identity must
be `Data`.** `Data` is a compiler-derived structural trait and is available as a generic
bound:

```wzi
fn relay<T: Data>(channel: Channel<T>, value: T) {
    channel.send(value)
}
```

A type has `Data` exactly when values of that type contain no language identity:

- `Int`, `Float`, `Bool`, and `String` are `Data`.
- Tuples, lists, maps, sets, deques, ordinary structs, and enums are `Data` exactly when
  every component they can contain is `Data`.
- Function types, `Task<T>`, `Channel<T>`, resources, and future identity-bearing types
  such as `Shared<T>` and actor references are never `Data`.
- A type parameter has `Data` only when its declaration says so.

`Data` has no implication to or from `Show`, `Eq`, `Ord`, or `Hash`. Those traits answer
which operations a value supports; `Data` answers whether an identity may own it. Using
`Eq` as a proxy happens to reject several identities today but would make an unrelated
operator trait carry the memory theorem and would silently admit any future opaque,
non-identity value that deliberately lacks equality.

The boundary is enforced in all equivalent spellings:

- `Channel<T>` is well formed only when `T: Data`;
- `Task<T>` is well formed only when `T: Data`;
- `channel` carries the bound through inference when no written `Channel<T>` type exists;
- `spawn expression` requires the expression's result type to be `Data`.

`send`, `receive`, `close`, and `join` consume a handle that must already be well formed;
they do not repeat the same bound and emit duplicate diagnostics. Thus written and
inferred handles reach one structural check, including generic code where no concrete
`Channel<T>` annotation appears.

Immutable aggregate and escaping-closure captures may contain existing identities. A
value update creates a new value root (and a copy-on-write path where applicable), so
those edges point from the new value toward older identities. Non-escaping closures may
share cells only for the synchronous call in which they are used; escape analysis prevents
them from being stored or returned. Task captures follow the same construction-time rule:
creating a task adds edges only from the new task to identities that already existed.

`Data` prevents a channel message or completed result from carrying an identity back
toward an older node after the owner has been published. Runtime-only scheduler links are
integer slot IDs, not reference-counted language edges. Consequently every new
language-heap identity edge either points backward in creation order or ends in
identity-free data.

The shared `Channel<T>` surface in [spec/11](../spec/11-concurrency.md) remains the
language. Structured scopes still prevent running tasks from escaping. The runtime's
whole-program all-blocked detector remains the liveness answer: if every task is waiting,
the program reports that it cannot make progress. The `specified` language makes no
static liveness or channel-endpoint leak-freedom guarantee.

Future identity-owned stores use `Data` by default. `Shared<T>` therefore requires a
`Data` payload in addition to any access/effect rules when it ships; this is the concrete
structural form of ADR-0032's acyclic-payload intent. A future endpoint discipline may
still be justified by topology or protocol evidence, but it would be a liveness feature
and would not replace this memory boundary.

## Rationale

The rule names the semantic distinction directly and applies at the only places where a
cycle can be completed. Banning identities everywhere would remove useful task and
channel collections. Making channels linear would change the concurrency model and still
leave task results to solve. A tracing collector or weak reference would add a second
memory mechanism solely to recover from graphs the type system can reject locally.

Structural derivation also keeps the rule compositional. A library can publish
`Envelope<T>` once; `Envelope<T>` is `Data` precisely under `T: Data`, without privileged
implementations, annotations on every field, or whole-program heap analysis.

## Consequences

- Programs may keep, copy, and pass task and channel handles, but may not send them
  through channels or return them from spawned work.
- Closures may still capture channels for local behavior, but a closure cannot become a
  channel message or task result.
- Pure recursive data remains legal; recursion that reaches an identity is rejected
  transitively at the boundary.
- The shipped derived-trait set is now `Show`, `Eq`, `Ord`, `Hash`, and `Data`; future
  `Json` remains the additional trait decided by ADR-0027.
- ADR-0031's endpoint-resource examples and theorem claims are historical, not pending
  implementation requirements.

## Revisit if

A required program genuinely needs an identity graph rather than an indexed data graph.
That is evidence for the region-based growth path recorded by ADR-0032, with the global
DAG theorem narrowed to the regionless fragment. It is not evidence for silently
weakening `Data` or adding a release-only leak.
