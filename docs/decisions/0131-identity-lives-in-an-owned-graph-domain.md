# ADR-0131: Identity lives in an owned graph domain

- Status: accepted
- Amended by: [ADR-0182](0182-scope-deterministic-leaves-the-language.md) (graph domains have no `deterministic` scope to be admitted in)
- Amended by: [ADR-0206](0206-a-graph-domain-is-a-tagged-value-whose-handles-are-checked-positions.md)
  (a handle is a tag, a slot and a generation, and resolves only in a domain of equal tag; a write is
  the index place `a[h]`, with no scoped-update call; a handle encodes as its three numbers anywhere,
  and remapping is ordinary code; `Graph` is a prelude type because a library cannot define an index
  place; a domain has no form at the component boundary; the seven sentences are quoted in its item 15)
- Amended by: [ADR-0207](0207-the-m4-compiler-uses-typed-ids-until-arenas-land-at-m6.md) ("written
  against the fixed design" means its laws, not its API, and typed id structs are not the "untyped
  integer ids" of the exit criterion)
- Amended by: [ADR-0213](0213-ten-corrections-close-the-m3-records-audit.md) (through ADR-0206, the Acceptance's round-trip sentence and the `Graph`
  bullet's traversal clause; through ADR-0207, the exit criterion is not judged at M4 and is judged at
  G-096, and the M4 compiler's typed ids are the DIY route of the Program with two defects removed)
- Date: 2026-09-04
- Supersedes: [ADR-0032](0032-shared-acyclic.md) "Regions are powerful and are a second
  memory model" (lines 90 to 95) and its Revisit if (lines 112 to 117)
- Supersedes: [ADR-0071](0071-identity-payloads-require-data.md) Revisit if (lines 131 to 136)
- Supersedes: the [decision index](README.md) rejection "Verona-style regions" as the
  growth path; regions remain not taken
- Amends: [design/memory.md](../design/memory.md) section Cycles, whose closing sentence
  named regions as the growth path
- Reaffirms: [ADR-0010](0010-memory-optimized-rc.md), the Decision of
  [ADR-0032](0032-shared-acyclic.md), and the Decision of
  [ADR-0071](0071-identity-payloads-require-data.md)

## Problem

Owner decision D09 in the [godfile](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/archive/godfile-2026-09-03.md) reads: "Ordinary
heap remains acyclic; owned graph/arena domains with typed handles are a committed
first-class model." Constitution item 6 states the same thing as law: "Ordinary Wizzy
values remain a DAG reclaimed by optimized RC. Cyclic and identity-rich structures use a
first-class owned arena/graph domain with safe typed handles. There is no global cycle
collector." G-096 names the platform: `Arena<T>` with typed generational handles and a
standard `Graph<Node, Edge>` layer.

The law it collides with knows exactly two routes to a cyclic structure, and takes
neither. [ADR-0032](0032-shared-acyclic.md) refused a collector for good and left one
door ajar at lines 90 to 95: "Verona-style regions (OOPSLA 2023; Pyrona, PLDI 2025)
confine cycles and free them at teardown, and they are genuinely the right answer for
shared graphs. They are also a whole second story about ownership layered on the first,
which is not simple. Recorded as **the researched growth path**: if shared graphs turn out
to be needed, regions are how, and the global theorem survives as a statement about the
regionless fragment." Its Revisit if says a real program needing a shared graph "is the
evidence that promotes regions from growth path to design, in a superseding ADR. It is not
evidence for a cycle collector, which stays refused."
[ADR-0071](0071-identity-payloads-require-data.md) repeats the door at lines 131 to 136:
"A required program genuinely needs an identity graph rather than an indexed data graph.
That is evidence for the region-based growth path recorded by ADR-0032, with the global
DAG theorem narrowed to the regionless fragment." The [decision index](README.md) carries
the same clause under "Verona-style regions", and
[design/memory.md](../design/memory.md) closes its Cycles section with "Regions remain
the researched growth path only if a real shared-graph program justifies a superseding
ADR."

The fork matters because the door is the wrong door. Every one of those sentences assumes
that when a shared graph arrives the answer is a second ownership model, and the cost of
not deciding is already being paid: the godfile's cost table names it as "Cyclic data
forced into DIY IDs." A program with parent edges, back edges, or a cycle builds its own
arena out of `List<T>` and `Int` today. The ids are untyped, a deleted slot is silently
reused, a stale index is a wrong answer rather than a diagnostic, and no tool can see that
the integers are references. The RC theorem holds by exporting its cost to user code,
where nothing checks it.

## Program

The compiler is the program. The self-hosting rehearsal in
[generated/selfhost/](https://github.com/wizards-ecosystem/wizards-ink/tree/evidence-2026-11-15-m2/generated/selfhost) keeps its symbols in a name-keyed table,
`signatures: Map<String, Signature>` and `scopes: List<Map<String, Ty>>` in
[checker.wzi](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-15-m2/generated/selfhost/src/checker.wzi), and its syntax as plain trees in
[ast.wzi](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-15-m2/generated/selfhost/src/ast.wzi). That is the flat shape a 2,298-line
rehearsal of a two-type language can afford. A compiler for the whole language needs a
symbol graph: a scope pointing at its enclosing scope, a call site pointing at its callee,
a callee pointing back at its callers, a type pointing at the types that mention it, with
mutual recursion closing cycles among functions and among types. The Rust compiler already
holds exactly that shape by the DIY route: `World` in
[crates/wizc/src/check/world.rs](../../crates/wizc/src/check/world.rs) is a set of vectors
indexed by `ModuleId(u32)`, `StructId(u32)`, `EnumId(u32)`, and `FnId(u32)` from
[types.rs](../../crates/wizc/src/check/types.rs), integer ids chosen because the
alternative is a reference graph the language has no place for. When the compiler is
written in Wizzy ([ADR-0127](0127-self-hosting-closes-the-compiler-not-the-runtime.md)),
that is the shape it needs, and today Wizzy offers only the untyped version of it.

The second program is ADR-0071's own revisit clause. A required program that "genuinely
needs an identity graph rather than an indexed data graph" is the self-hosted compiler,
and the [retained rehearsal evidence](../../generated/README.md#rehearsal-evidence) already lists
the compiler as the required program. ADR-0032's trigger, a graph that "cannot be
expressed as indices into a `Shared<Map>`", is met by the same crucible: a symbol graph
as `Shared<Map<Int, Symbol>>` is the DIY route with a lock on it.

```wzi no-parse
struct Symbol {
    name: String
    parent: Option<Handle<Symbol>>
    callers: List<Handle<Symbol>>
}

fn record_call(symbols: inout Arena<Symbol>, caller: Handle<Symbol>, callee: Handle<Symbol>) {
    symbols.update(callee, fn(node) { node.callers.push(caller) })
}
```

## Decision

**Cyclic and identity-rich structure lives inside an owned domain: `Arena<T>` with typed
generational handles, and a standard `Graph<Node, Edge>` layer built on it. The ordinary
heap stays a DAG reclaimed by optimized reference counting, `Shared<T>` still requires
`Data`, there is no `Weak<T>`, and there is no cycle collector, ever.** This is a third
route. It is not Verona-style regions, which are a second ownership model with their own
reference kinds, and it is not a collector, which makes reference counting incomplete. It
is a value that owns a domain, and handles that name slots of that domain. The rules:

- The arena owns storage. An `Arena<T>` is one ordinary value with value semantics, the
  way a `List<T>` is; the slots inside it are not language identities and carry no counts
  of their own.
- Handles are values: a slot index and a generation, `Copy` and `Data`. A handle names a
  slot of one domain. It is not a pointer, it keeps nothing alive, and it is meaningful
  only against the arena it came from.
- Relationships may cycle inside the domain. A node holds handles to any node, including
  its parent and itself, because a handle is data and closes no reference-counted edge.
- Stale access is checked. Removing a slot advances its generation; a handle carrying the
  old generation is stale, and a stale lookup answers `None` from `get` and traps at
  indexing, the same split `List<T>` already has between `get` and `[]`.
- Dropping the arena reclaims the whole domain in one step. Nothing inside it needs a
  count to reach zero, which is why cycles inside it cost nothing.
- No raw interior reference escapes. A read hands out a value; a write is an exclusive
  element projection scoped to the call, the mechanism
  [ADR-0106](0106-mutating-iteration-is-an-exclusive-element-projection.md) fixed for
  lists, so no binding ever holds the inside of a domain across a statement.
- Mutation is scoped: the arena is mutated through an `inout` place or a scoped update on
  one slot, and the projection ends when the update does.
- Serialization remaps handles explicitly. A domain serializes as a whole, slots and
  generations included, under [ADR-0027](0027-serialization.md); a bare handle has no
  serialized form outside its domain, so no serialized value ever carries an index into a
  domain the reader does not hold.
- Task sharing follows the actor and advanced shared-state rules of
  [ADR-0135](0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md). An arena
  crosses a task boundary as a value, moved or copied under
  [ADR-0132](0132-a-resource-may-move-between-tasks-atomically.md); a live domain that two
  tasks read is owned by an actor or by advanced shared state, and `Shared<Arena<T>>` is
  well formed exactly when `T: Data`, by ADR-0071's rule unchanged.
- `Graph<Node, Edge>` is a standard-library layer over `Arena<T>`, with typed node and edge
  handles, adjacency in both directions, and traversal that does not recurse on the host
  stack. It adds no mechanism the arena does not have.
- The design is fixed before the Foundation Baseline: the M3 design document under
  `docs/design/` fixes the handle spelling and the method surface, and lands under this
  record rather than superseding it. The implementation lands at M6. Until then both names
  are ordinary user names, which [ADR-0122](0122-the-freeze-covers-what-compiles.md)
  places in its third case: nothing depends on their absence, so no reservation is needed.

## Rejected

- **A global cycle collector.** Refused at identity level, in ADR-0032's words "not in
  release, not in debug, not as an escape hatch", and in the godfile's list of refusals.
  It makes reference counting incomplete, so every guarantee that rests on deterministic
  frees becomes a guarantee about the collector's schedule instead. A domain reclaims
  cycles at teardown without a second reclamation mechanism.
- **Verona-style regions as a second memory model.** Regions exist to give a language with
  reference semantics an object graph that is shared and mutated inside and sealed from
  outside, and they carry their own reference kinds, viewpoint rules, and freezing to do
  it. Wizzy's ordinary values already do not alias, so a region's isolation machinery
  answers a question Wizzy never asks; what is missing is only a place where relationships
  may cycle. Two memory models for one language is the kill reason ADR-0032 itself gave,
  and it stands.
- **DIY integer ids forever.** The status quo, and the cost the godfile names. It keeps
  the theorem by pushing the graph into `List<T>` and `Int`, where a handle has no type, a
  reused slot has no generation, a stale index is a silent wrong answer, and no tool knows
  the integers are references. A language whose own compiler cannot state its central data
  structure has not solved the problem; it has declined to.

## Interactions

- Memory: the language heap outside domains is unchanged and stays a DAG; a domain is one
  node of that DAG. Inside a domain there are no reference counts, which is what makes
  cycles free and teardown one step. `Arena<T>` is `Data` exactly when `T` is, so ADR-0071's
  boundary needs no new case.
- Effects: none. Arena and graph operations are pure and deterministic, so a domain is
  admitted where `Shared<T>` is not, including `deterministic` scopes.
- Authority: none.
- Concurrency: a domain crosses a task boundary as a value; a live domain shared between
  tasks is owned by an actor or by advanced shared state under ADR-0135, and a handle sent
  through a channel is data, meaningful only to a receiver holding the same domain. T5 in
  the [formal design](../design/formal.md) is unaffected because no slot is a guest place
  of its own.
- Tooling: `wzi explain-memory` reports a domain as one allocation with its slot count; a
  stale-handle trap names the domain and the handle; the compiler-facing queries expose
  the handle contract like any other prelude type.
- Native and component boundaries: a domain crosses a component boundary by copy, as every
  value does under [ADR-0026](0026-interop-components.md); a generated native binding
  under [ADR-0128](0128-there-are-two-foreign-boundaries.md) never receives a handle as a
  pointer and never keeps an interior reference into a domain.
- Self-hosting: the compiler's symbol graph, dependency graph, and typed syntax tables are
  the first consumer, and the reason the design is fixed at M3 rather than with the
  implementation: the self-hosted compiler of
  [ADR-0127](0127-self-hosting-closes-the-compiler-not-the-runtime.md) is written against
  the fixed design.

## Migration status

The design is fixed pre-baseline, at M3, and the implementation lands at M6, after the
Public Preview, under the stages of [ADR-0126](0126-stability-is-earned-in-stages.md). A
project pinned to the Foundation Baseline or the preview language level experiences no
change: no existing program changes meaning, and `Arena<T>` and `Graph<Node, Edge>` arrive
as prelude types at the M6 language level. Pre-baseline changes need no migration epoch
([ADR-0104](0104-unreleased-semantics-need-no-migration-epoch.md)).

> **Sequencing note, 2026-09-07.** G-112 at M4 precedes G-096 at M6, so the route by
> which the self-hosted compiler obtains an implementation of the design this record fixes
> is a [decision point](../../ROADMAP.md#decision-points), decided by the M3 design
> document. This note changes nothing this record decides.

## Acceptance

research gate: G-096 at M6 in [ROADMAP.md](../../ROADMAP.md). The gate holds when seven
programs run on every backend: a compiler symbol graph, a cyclic dependency graph, a
structure with parent and back edges, deletion followed by slot reuse, a stale handle
answering `None` and trapping at indexing, a large traversal that does not grow the host
stack, and a persistence round-trip that remaps handles explicitly. The exit criterion is
the godfile's: no user invents untyped integer ids to preserve the RC theorem.

## Rationale

The two old routes were framed as the only two because both come from languages with
reference semantics, where the question is how to let references form cycles safely. Wizzy
does not have that question. Its values do not alias, so the only thing it lacks is a
place where relationships may cycle, and the answer to that is a value that owns a domain.
Typed generational handles are the proven form of it: Rust's `slotmap` and
`generational-arena` crates, `petgraph`'s node and edge indices, entity-component systems
in every production game engine, and Vale's generational references, which
[design/memory.md](../design/memory.md) lists among the candidates watched. Each keeps a
whole graph in one owner, names nodes by index plus generation, and turns a stale access
into a checked failure rather than a dangling pointer. None needs a collector and none
needs a second ownership discipline.

Against regions the difference is what the user learns. A region system arrives with
region-typed references and rules for moving between them, and every user meets those
rules at the boundary of any graph. An arena arrives as one more prelude collection with a
handle type, and the rules a user learns are the rules of `List<T>` plus one: a handle
outlived by its slot is stale. That is the whole surface, and it is why this is a third
route rather than a cheaper spelling of the second.

The theorem survives. ADR-0032 stated it as "the safe fragment ⇒ every heap is a DAG ⇒ RC
is complete", and it remains true of the domain-free fragment with the arena boundary
added: the language heap is a DAG whose nodes include arenas, no reference-counted edge
crosses into a domain, and inside a domain there are no counts to complete. The claim
keeps the class the [formal design](../design/formal.md) assigns it; this record adds a
boundary to the statement, not evidence for it.

ADR-0032 asked for a real program before promoting anything from growth path to design.
That program is the compiler, the crucible the whole project is measured against, and its
arrival is evidence about which design, not only that one is needed. The revisit trigger
fired; the answer it presupposed was replaced on the evidence that fired it.

## Revisit if

A program needs identity that cannot be confined to a domain: a node that must be
addressed from two domains that neither owns, or that must outlive the arena that holds
it, in a way no handle and no owning value expresses. That is evidence about the model,
to be answered by a superseding record about domains. It is not evidence for a cycle
collector, which stays refused at identity level.
