# ADR-0132: A resource may move between tasks atomically

- Status: accepted
- Amended by: [ADR-0209](0209-observable-cleanup-is-lexical.md) (a value left in a buffer is closed when the channel's last handle is released at its lexical point)
- Amended by: [ADR-0182](0182-scope-deterministic-leaves-the-language.md) (the amendment of ADR-0088's owners has no form left to apply to)
- Amended on 2026-10-10 by [ADR-0155](0155-milestone-evidence-follows-delivery-stages.md): current tasks, channels and resources qualify at M1; capability delegation, foreign resources, supervision and actors extend the same ownership model in their delivery stages.
- Amended by: [ADR-0184](0184-a-capability-is-a-value-its-minting-module-narrows.md) (the delegation primitive is `delegate`, `Delegated<C>` and `receive`)
- Date: 2026-09-04
- Supersedes: [ADR-0071](0071-identity-payloads-require-data.md) Decision bullets
  (lines 42 to 62) for `Transfer`-eligible linear resources and exclusive capabilities;
  `Data` stays the rule for identity-bearing payloads
- Supersedes: [ADR-0082](0082-linearity-is-structural.md) lines 44 to 45 for the same
  values
- Amends: [ADR-0031](0031-liveness.md) §4 and [ADR-0083](0083-one-runtime-driver.md),
  whose termination protocol now includes a cancellation-atomic handoff
- Amends: [ADR-0088](0088-deterministic-scopes-count-owners-by-task.md), where owners
  are counted by task

## Problem

This record is the transfer decision of the
[source program](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/archive/godfile-2026-09-03.md): owner decisions D10 ("Eligible
linear resources and exclusive capabilities may transfer between tasks atomically;
ownership and cleanup move") and D11 ("Ordinary data preserves value semantics across
task boundaries; physical move/copy is an optimization and expensive copies are
observable"), carried by ledger items G-051, G-052, and G-092.

The law it collides with is the blanket `Data` bound at every identity-owned store.
[ADR-0071](0071-identity-payloads-require-data.md) decides that "every value that can be
installed behind an already-published language identity must be `Data`" and lists
"Function types, `Task<T>`, `Channel<T>`, resources, and future identity-bearing types"
as never `Data`. [ADR-0082](0082-linearity-is-structural.md) keeps that boundary when it
makes linearity structural: "`Task`, `Channel`, and future identity-owned stores continue
to require `Data` for their payload. Because resources and resource-containing aggregates
are not `Data`, ADR-0071's identity boundary remains unchanged."

That bound does two jobs at once. It keeps the reference-counted heap acyclic, which is
the job ADR-0071 was written for and which this record keeps. It also forbids a socket, a
file, or a transaction from ever reaching a worker task, which ADR-0071 never argued for:
its cycle example is a closure that captures the channel it is sent through, and a
uniquely owned resource cannot be that closure. The second job is a cost with no matching
benefit, and it is the reason [examples/v0.2/resources.wzi](../../examples/v0.2/resources.wzi)
and [examples/v0.2/concurrency.wzi](../../examples/v0.2/concurrency.wzi) are two halves of
one program that cannot meet: a `Ledger` has exactly one owner and a `scope` has tasks,
and no accepted program hands the one to the other.

The only prior route to a resource crossing was ADR-0031's endpoint-resource surface,
which did not ship and which the [decisions index](README.md) rejects as the default
surface. Nothing in the retained law says what happens to a linear value that is in
flight when its task is cancelled, its channel closes, or its scope retires.

## Program

[examples/v0.2/resources.wzi](../../examples/v0.2/resources.wzi) declares `Ledger` as a
`resource` and shows `handoff`, where a moved `Ledger` "is gone from here".
[examples/v0.2/concurrency.wzi](../../examples/v0.2/concurrency.wzi) shows `produce`
running in a spawned task and a `Channel<Int>` connecting it to its consumer. The program
that joins them is refused today at `Task<Ledger>` and `Channel<Ledger>`:

```wzi no-parse
fn audit(name: String) -> Result<Int, String> uses io {
    var l = try open(name)
    scope {
        let worker = spawn record_all(l, [10, 32])   // moves l; l is unavailable below
        let l = worker.join()                        // the one join moves it back
        let sum = total(&l)
        close(l)
        Ok(sum)
    }
}
```

[docs/research/linear-channel-endpoints.md](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/linear-channel-endpoints.md)
records the alternative of making the channel itself linear, with the four questions it
leaves open.

## Decision

**A value crosses a task boundary in the mode its type gives it, exactly one side owns it
at every instant of the handoff, and the compiler derives which mode applies.** The
compiler-derived property is `Transfer`. `Data` implies `Copy`
([ADR-0082](0082-linearity-is-structural.md) lines 59 to 60), and every `Data` type has
`Transfer` by copying: a `Data` value is copied semantically and the sender stays valid.
`Transfer` is a separate property a linear type may have: a linear type has it exactly
when every component it can contain is `Data` or a `Transfer` linear type, and such a
value moves, after which the sender's binding is unavailable in the way
[ADR-0082](0082-linearity-is-structural.md) already defines for any move. A linear type
that can contain an identity handle, a task-bound resource, or a non-`Transfer` component
is task-bound, and a send, `spawn` argument, or spawned result of that type is refused
with a diagnostic naming the component. A copyable ordinary capability is not `Transfer`
by copying; it is delegated explicitly according to its capability contract, so the
delegation is visible where authority is audited. An exclusive or resource capability
moves. A native resource is task-bound unless its generated binding contract
([ADR-0128](0128-there-are-two-foreign-boundaries.md)) proves transfer safety. Other
`Copy` types that are not `Data`, which is to say function values and task and channel
handles, stay behind `Data` exactly as ADR-0071 decided. Ordinary data keeps value
semantics across every task boundary: the compiler moves unique last-use storage or
copies when separation requires it, semantics never depend on which happened, and the
cost is visible in `wzi explain-memory`, in profiler events, in a lint for large sends
of unknown size, and in counters that distinguish move, copy, and promote. A `Task<T>`
whose `T` is linear is linear by ADR-0082's structural rule, so `join` moves the result
out once and a second `join` is a move error; a `Channel<T>` handle stays `Copy`, because
the channel identity, not the handle, owns what is in flight. At every handoff exactly one
side owns the value: until the receiving identity has taken it the sender owns it, and
afterwards the channel buffer, the task, or the joining binding does. Cancellation,
panic, channel close, supervisor failure ([ADR-0130](0130-a-bug-kills-a-fault-domain-and-a-supervisor-reports-it.md)),
and task retirement can neither duplicate nor lose it: a value left in a buffer or in an
unjoined task result is closed by the structural cleanup fold of ADR-0082 when its owner
retires, and no exit path in ADR-0083's termination protocol skips that fold.

The acyclicity argument of [ADR-0071](0071-identity-payloads-require-data.md) lines 88 to
92 is unchanged in force and restated here for the new crossing. A move has exactly one
owner, so the crossing edge from the identity-owned store to the moved value is a move,
not a share: no other path in the heap reaches the moved value, and the moved value's own
components are `Data` or linear values with the same property. Runtime-only scheduler
links remain integer slot IDs, not reference-counted language edges. Consequently every
new language-heap identity edge still points backward in creation order or ends in
identity-free data, and the ordinary heap stays acyclic without a collector, which is the
boundary [ADR-0131](0131-identity-lives-in-an-owned-graph-domain.md) keeps.

`Transfer` lands at M1 and amends four sentences of retained law, each named so the M1
change is an edit and not a search:

- [design/concurrency.md](../design/concurrency.md) lines 125 to 127, "Every channel
  message and completed task result must satisfy the structural `Data` bound" through
  "cannot cross those identity-owned boundaries";
- [spec/11](../spec/11-concurrency.md) line 37, "must satisfy `Data`"; line 64,
  "`Task<T>` requires `T: Data`"; and line 165, "Its payload must satisfy `Data`: a
  channel cannot own a function, task, channel, resource, or a value containing one";
- [formal/core.md](../formal/core.md), the T5 premise near line 745, "spawn copies `Copy`
  captures and identity-owned payloads require `Data`". The T5 statement is extended with
  the move case (a moved value has one owner on each side of the step) and its evidence
  class stays `specified`; this record adds no `argued` or `mechanized` claim.

## Rejected

- `Data` only, forever: real sockets, files, and transactions cannot be handed to a
  worker, so every service that owns a connection per request is written around the
  language instead of in it. The bound was doing a job ADR-0071 never asked of it.
- Linear channel endpoints as the default surface: researched in
  [linear-channel-endpoints.md](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/linear-channel-endpoints.md) and rejected
  in the [decisions index](README.md) because the endpoint-transfer analysis did not
  ship, changed the specified shared-channel model, and would not close task-result
  identity cycles. It also makes the channel the linear thing when the payload is, which
  is the wrong object: the question is what may be owned, not who may send.
- A runtime check at the receiver that refuses a duplicated linear value: two behaviours
  for one program, and a check that fires after the duplicate exists. Linearity is
  static under ADR-0082 and stays so across a task boundary.
- A second wrapper type (`Owned<T>` or a `move` keyword at the send): a second move
  syntax where the type already decides whether a use copies or moves, refused by the
  same sentence of ADR-0082 that refused it for aggregates.

## Interactions

- Memory: the send ladder in [design/memory.md](../design/memory.md) is the mechanism;
  a unique root moves and an aliased one deep-copies, and this record adds the case
  where the type forbids the copy. The DAG stays a DAG by the argument above; no
  promotion, no atomic counts, no collector.
- Effects: cleanup moves with the value. A task that receives a resource acquires its
  `close` in its own inferred facts, exactly as a function that abandons a `T` forwards
  `T`'s cleanup capture under ADR-0082. The sender's facts lose it after the move.
- Authority: a `Copy` capability such as the root `Caps` of
  [ADR-0123](0123-a-root-grant-is-what-was-checked-and-permitted.md) is delegated
  explicitly, never smuggled by copy, so `wzi capabilities` and the audit of
  [ADR-0129](0129-a-conventional-host-runs-open-and-a-build-runs-sealed.md) see every
  task that holds authority. An exclusive capability moves and is held by one task.
- Concurrency: ADR-0083's termination protocol gains the atomic-handoff rule stated in
  the Decision; ADR-0088's owner counting is unchanged for channel roles, and a task that
  receives a task-bound value does not exist because the send is refused. Actor mailboxes
  cross under the same modes when actors arrive under
  [ADR-0135](0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md).
- Tooling: `wzi explain-memory` reports the mode of every crossing site; the profiler
  emits a move, copy, or promote event per send; the lint names a send whose payload
  size is unknown and unbounded; the counters are part of the run report.
- Native and component boundaries: a native resource is task-bound by default and gains
  `Transfer` only through its generated binding contract; a component-held resource
  follows the native default. Neither boundary can be used to smuggle an identity
  across a task, because a native or component handle is not `Data`.
- Self-hosting: none. The compiler pipeline holds no resource across a task boundary,
  and the [self-hosting rehearsal](https://github.com/wizards-ecosystem/wizards-ink/tree/evidence-2026-11-15-m2/generated/selfhost) uses no channels of
  resources. M1 precedes the Foundation Baseline, so the self-hosted compiler of
  [ADR-0127](0127-self-hosting-closes-the-compiler-not-the-runtime.md) builds on this law.

## Migration status

M1 (v0.3, part 1), pre-baseline under
[ADR-0126](0126-stability-is-earned-in-stages.md). The change is a widening: every
program this record admits is refused today, so no accepted program changes meaning, the
forms sit in [ADR-0122](0122-the-freeze-covers-what-compiles.md)'s third case, and no
migration epoch is needed ([ADR-0104](0104-unreleased-semantics-need-no-migration-epoch.md)).
A pinned project experiences nothing.

## Acceptance

research gate: the G-051 and G-092 gates at M1, which are one test corpus. The corpus
covers sockets, files, transactions, capabilities, aggregates, cancellation races, task
results, channel buffers, and cycle attempts, plus exhaustive state-machine tests over
rendezvous and buffered channels in which every interleaving of send, receive, close,
cancel, panic, and retire leaves the value with exactly one owner or closed exactly once.
G-092's actor-mailbox cases join the corpus at M6 with ADR-0135. G-052's acceptance,
near-identical aliased and unique programs with identical values and different cost
reports, is the same gate's cost half.

## Rationale

The one-owner property is the whole reason a move is safe where a share is not, and it is
already what the language means by a resource: ADR-0082 made linearity structural so that
`Option<File>` needs no special case, and this record extends the same fold across the
one boundary it stopped at. A task boundary is not a new kind of place; it is a place
whose owner is another task. The literature route of moving ownership between concurrent
parties is the same one the [endpoints research](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/linear-channel-endpoints.md)
cites (linear pi-calculus, session types, Rust's move-only `oneshot::Sender`), and the
industry route of Rust's `Send` is the closest prior art: a derived property that says
what may cross, with the move already meaning what it means everywhere else. This record
differs from `Send` in keeping `Data` as a separate, stronger property so the heap
argument stays local, and in refusing an unsafe escape hatch.

Value semantics for ordinary data was decided by ADR-0003 and is not reopened. What D11
adds is the observability: a copy that is O(n) in a send is a real cost, and a language
that hides it behind "semantically a copy" invites the same surprise at scale that
copy-on-write strings invite in a loop. The counters and the lint make the optimization a
fact the tools can show rather than a promise the programmer has to trust.

Atomic handoff is required rather than best-effort because the alternative is a leak or
a double close that appears only under cancellation, which is the case ADR-0082 already
shields cleanup for. The protocol has one exit path and it already runs the fold; the
record only says that a value in flight is owned by the store, so the fold finds it.

## Revisit if

- A transfer needs a shared owner: two tasks that must both hold the same live resource,
  where neither a move nor a copy is the program's meaning. That is evidence for the
  owned graph domain of [ADR-0131](0131-identity-lives-in-an-owned-graph-domain.md),
  where a typed handle can be held twice, not evidence for weakening the `Data` boundary
  at an identity-owned store.
- The M1 corpus finds a cancellation interleaving in which the store's fold and the
  sender's unwind both reach the value. The answer is a repair of the protocol under
  ADR-0083, and a superseding record only if the repair changes what a program observes.

**Amended 2026-11-09.** [ADR-0184](0184-a-capability-is-a-value-its-minting-module-narrows.md) names the delegation this record leaves to "its capability contract": `delegate(cap)` makes a `Delegated<C>`, a linear `Transfer` value, and `receive(d)` unwraps it. A capability still crosses a task boundary only that way.
