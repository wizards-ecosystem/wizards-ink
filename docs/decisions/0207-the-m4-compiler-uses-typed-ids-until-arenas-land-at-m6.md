# ADR-0207: The M4 compiler uses typed ids until arenas land at M6

- Status: accepted
- Date: 2026-11-15
- Amends: [ADR-0131](0131-identity-lives-in-an-owned-graph-domain.md) in two sentences, in item 5
  of the Decision: its Interactions' "the self-hosted compiler ... is written against the
  fixed design" and its Acceptance's exit criterion "no user invents untyped integer ids to preserve
  the RC theorem", the second stated as an amendment, not a reading, by the note of 2026-11-16
- Amended by: [ADR-0213](0213-ten-corrections-close-the-m3-records-audit.md) (the exit criterion is amended, not read; the bootstrap hop is an extension), [ADR-0225](0225-the-fixed-point-is-held-with-the-checks-it-cannot-replace-and-the-frozen-seed-keeps-running.md) (what else forces a hop)
- Extends: [ADR-0127](0127-self-hosting-closes-the-compiler-not-the-runtime.md) (once the compiler
  adopts a feature the frozen seed lacks, the bootstrap chain gains a hop: the seed builds the last
  compiler written without it, and that compiler builds the next; the seed is never refrozen to add a
  feature)
- Reaffirms: [ADR-0127](0127-self-hosting-closes-the-compiler-not-the-runtime.md) (the M4 compiler
  is written in the Foundation Baseline's language level) and
  [ADR-0206](0206-a-graph-domain-is-a-tagged-value-whose-handles-are-checked-positions.md) (the
  design it adopts at M6)
- Closes: the [decision point](../../ROADMAP.md#decision-points) on how the self-hosted compiler of M4
  obtains graph domains that are implemented at M6

## Problem

G-112, the compiler written in Wizzy, is M4 work; G-096, which implements `Arena<T>` and
`Graph<N, E>`, is M6 work. ADR-0131 names the compiler as the domain's first consumer and says it is
"written against the fixed design". The roadmap leaves three routes on file and two constraints: no
temporary API is invented, and no M6 work moves silently.

## Program

Three programs show what the compiler holds.

- The rehearsal, [generated/selfhost/src/](https://github.com/wizards-ecosystem/wizards-ink/tree/evidence-2026-11-15-m2/generated/selfhost/src), 2,395 lines, has no
  identities at all: recursive enums for syntax, `signatures: Map<String, Signature>` and a scope
  stack `List<Map<String, Ty>>` in [checker.wzi](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-15-m2/generated/selfhost/src/checker.wzi).
- Stage 0's checker `World` ([crates/wizc/src/check/world.rs](../../crates/wizc/src/check/world.rs))
  is a set of vectors indexed by typed `u32` ids that derive `Eq` and `Hash`, and some `Ord`
  ([types.rs](../../crates/wizc/src/check/types.rs)), and keys maps by them. Its tables only grow
  within a pass, with two exceptions: inference rolls its append-only buffers back by truncation
  ([check/transaction.rs](../../crates/wizc/src/check/transaction.rs)), and conformances are
  compacted by swap and truncate ([check/world/derived.rs](../../crates/wizc/src/check/world/derived.rs)).
- Stage 0's incremental spine removes and reuses. Six stores live in generational slots with owner
  counts and hash-consing indexes ([crates/wizc/src/db/arena.rs](../../crates/wizc/src/db/arena.rs)):
  roots ([db/root.rs](../../crates/wizc/src/db/root.rs)), texts
  ([db/intern.rs](../../crates/wizc/src/db/intern.rs)), and sources, modules, roles and programs
  ([db/accounting/arenas.rs](../../crates/wizc/src/db/accounting/arenas.rs)). The language server
  also removes open programs and re-points an index
  ([service/edit.rs](../../crates/wizc/src/service/edit.rs)).

In today's Wizzy, an append-only table and a removable store read:

```wzi
pub struct FnId {
    index: Int
}

pub struct FnItem {
    name: String
    callers: List<FnId>
}

pub struct Fns {
    items: List<FnItem>
}

pub fn add(fns: inout Fns, item: FnItem) -> FnId {
    fns.items.push(item)
    FnId(index: fns.items.len() - 1)
}

pub fn record_call(fns: inout Fns, caller: FnId, callee: FnId) {
    fns.items[callee.index].callers.push(caller)
}

pub struct SourceKey {
    serial: Int
}

pub struct SourceRecord {
    path: String
}

pub struct Sources {
    next: Int
    records: Map<SourceKey, SourceRecord>
    by_path: Map<String, SourceKey>
}

pub fn admit(sources: inout Sources, path: String) -> SourceKey {
    if let Some(key) = sources.by_path[path] {
        return key
    }
    let key = SourceKey(serial: sources.next)
    sources.next += 1
    sources.records[key] = SourceRecord(path: path)
    sources.by_path[path] = key
    key
}

pub fn forget(sources: inout Sources, key: SourceKey) {
    if let Some(record) = sources.records.remove(key) {
        let _ = sources.by_path.remove(record.path)
    }
}
```

A forgotten key answers `None` from `sources.records[key]` for the rest of the run, because no later
`admit` issues its serial again.

## Decision

**Until G-096 lands at M6, the self-hosted compiler holds its graphs in ordinary Wizzy: an append-only
table is a `List<T>` indexed by a typed id struct, and a store whose records are removed is a `Map`
keyed by a serial that is never reused. At M6 the compiler adopts `Arena<T>` where the tag check and
removal pay. No early arena is built, no temporary API is invented, and no M6 work moves.**

1. **Append-only tables.** A table is a `List<T>`, and its id is a plain `pub struct FnId { index:
   Int }`. The id is typed, so a `ScopeId` passed for a `FnId` is a type error, and it is forgeable:
   any module may write `FnId(index: 7)`. It derives `Eq`, `Ord`, `Hash`, `Show`, `Data` and
   `Transfer`, and a JSON encoding where its module imports `std.json`, so ids key maps, appear in
   diagnostics and cross tasks. They are not `opaque`: an opaque type has none of those traits
   outside its module and stays on its task ([spec/09](../spec/09-modules.md#opaque-public-types),
   [spec/10](../spec/10-traits.md)). An index out of range panics, as `xs[i]` does.
2. **Removable stores.** A store is a `Map<Key, Record>` whose key is a `pub struct` holding an
   `Int` serial, issued from a counter the store holds and never reused. A removed key answers `None`
   exactly, with no generations, and `Map.remove` is amortized O(1)
   ([ADR-0095](0095-removing-a-map-entry-is-constant-time.md)). A hash-consing index is a second
   `Map`, as `by_path` is in `Sources`, and an owner count is a field of the record. Stage 0's six
   stores and the language server's open programs take this form.
3. **What is checked, and what is not.** Within one pass that only appends, an id cannot name the
   wrong entry. Two things can leave a stale id unchecked: rolling a table back to a saved copy, as a
   speculative inference does, and rebuilding a table for a new revision. An id minted inside a
   rolled-back speculation, or held from the previous revision, then names whatever entry later takes
   its index. Where an id can outlive either, the id struct carries a `revision: Int` field and the
   table's accessors compare it, written by hand, until M6. No compiler module reimplements a
   generational slot store, with slot reuse and generations; that would be the temporary API the
   decision point forbids.
4. **Adoption at M6.** The record that implements G-096 migrates the removable stores, and every
   table that is rebuilt per revision, to `Arena<T>` with the revision or module as the tag, which is
   the check item 3 writes by hand. It also states whether the purely append-only tables move:
   `Arena` gives them a tag check they may use and generations they cannot. That migration is
   G-096's "compiler symbol graph" program.
5. **Two readings of ADR-0131, recorded as amendments of its wording.**
   - "The self-hosted compiler ... is written against the fixed design" means the design's laws, not
     its API: typed ids, checked absence, no interior references, and value semantics throughout. The
     compiler is written against ADR-0206's laws at M4 and its API at M6.
   - The exit criterion "no user invents untyped integer ids to preserve the RC theorem" is not met
     or broken by typed id structs: a `FnId` is typed, so it is not the "untyped integer id" the
     criterion names. It is forgeable, which the criterion does not ask about, and where staleness
     matters item 3 checks it. The criterion is judged at G-096, against programs that have
     `Arena` to choose.

**The costs of this route**, stated so none moves silently:

- G-096's compiler-scale evidence moves from M4 to M6.
- The compiler carries two idioms, list tables and serial maps, until M6, and reads `fns.items[id.index]`
  where an arena would read `fns[id]`.
- The removable stores and the rebuilt tables migrate at M6.
- Hand-written revision checks are as good as the code that writes them until then.
- Once the compiler's source uses `Arena`, the frozen stage-0 seed of G-114 cannot build it directly,
  because stage 0 has no `Arena`. The bootstrap chain then gains a hop: the seed builds the last
  compiler written without arenas, and that compiler builds the current one. The seed stays as
  frozen and as auditable as [ADR-0127](0127-self-hosting-closes-the-compiler-not-the-runtime.md)
  requires.

## Rejected

- **Pull an early `Arena` implementation forward under the Gate 2 blocker rule.** The rule pulls an
  item only when a blocker named in Gate 2 needs it ([ROADMAP.md](../../ROADMAP.md);
  [vision.md](../vision.md#identity-register)). The compiler needs typed ids, exact absence and a
  revision check, and today's Wizzy expresses all three, so the rule does not fire. Pulling it
  forward would put before G-112 the prelude types, the slot hop in `WritePath` on the VM, the tree
  walker and Cranelift, G-109's ahead-of-time support for them with no VM fallback, their JSON
  codecs and the reclamation counters, and it would freeze a deferred surface into the preview's
  language level. ADR-0127 also writes the M4 compiler in the Foundation Baseline's language level,
  which has no `Arena`.
- **No dependency on graph domains at all.** The compiler keeps the rehearsal's shape, or typed
  tables, forever. String-keyed maps pay a hash per resolution over an IR with millions of edges,
  hand-written revision checks never become the domain's tag check, and G-096 loses the consumer
  ADR-0131 names as the reason the design is fixed at M3. This route is that one with an adoption
  point.
- **Refreeze the seed with `Arena` support** when the compiler adopts it. Adding a feature to stage
  0 is maintaining it, and ADR-0127 makes stage 0 a frozen seed, not a maintained sibling. The seed
  is never refrozen to add a feature; the bootstrap hop carries the chain instead.

## Interactions

- **Memory:** tables and stores are copy-on-write values; a read is O(1) and shares storage. A
  `Map` holds a removed entry's slot until its next compaction
  ([spec/03](../spec/03-types.md#collections)).
- **Effects, authority:** none.
- **Concurrency:** ids are `Transfer`, so a parallel checker copies or moves tables as values.
- **Tooling:** none.
- **Native and component boundaries:** none. Ids are plain structs, so G-109 compiles them with no
  new runtime support.
- **Self-hosting:** this record.

## Migration status

M4, compiler-internal. No language change, and no pinned project experiences anything.

## Acceptance

Research gate G-112 at M4, with its own corpus, protocol, package, native and component gates, and
at review no compiler module that keeps a slot free list or a generation counter. Research gate
G-096 at M6, whose compiler symbol graph is the migration of item 4.

## Rationale

A compiler's graphs are mostly append-only within a compilation, which is why rustc, rust-analyzer
and Cranelift use typed index vectors. Generations earn their place where records are removed and
slots reused, and a tag earns its place where a table is rebuilt while ids into the old one are
still held. Both exist in the compiler, in the incremental spine and across revisions, and both have
an exact ordinary-Wizzy form until M6: a serial that is never reused, and a revision field. That is
enough to write the compiler against ADR-0206's laws now without inventing the API it fixes, and it
leaves the migration at M6 something to gain: the tag check that the revision field writes by hand.

## Revisit if

- The M4 query service's memory or time is dominated by `Map` tombstones or hashing on removable
  records. That is a measurement under
  [ADR-0176](0176-performance-numbers-are-information-not-doors.md), and evidence for the early
  implementation under the Gate 2 rule.
- A stale id escapes a speculation or a rebuild in the M4 compiler unchecked and produces a wrong
  answer, which is evidence that the hand-written check does not hold at the compiler's scale.
- The M6 migration finds no check or cost it improves, which is evidence about ADR-0131's premise
  that the compiler needs a domain, for a record about domains.

**Amended 2026-11-16 by [ADR-0213](0213-ten-corrections-close-the-m3-records-audit.md).** Two changes.

- The bootstrap hop is a rule of the chain, not a cost of this route alone, and this record extends ADR-0127 with it. Item 6 reads: once the compiler adopts a feature the frozen seed lacks, the bootstrap chain gains a hop: the seed builds the last compiler written without the feature, and that compiler builds the next. The seed is never refrozen to add a feature. G-114's acceptance gains that every hop compiler between the seed and the compiler of record is retained and rebuildable from the seed.
- Item 5's second bullet is an amendment of ADR-0131's exit criterion, and reads: the exit criterion "no user invents untyped integer ids to preserve the RC theorem" is not judged at M4. The M4 compiler's typed id structs are the DIY route ADR-0131's Program describes, with the untyped defect removed and, for removable stores, slot reuse removed; the criterion is judged at G-096, against programs that have `Arena` to choose. Item 5's first bullet gains: ADR-0131's reason for fixing the design at M3 is met in part: the M4 compiler is written against its laws, and its API is first used by the M6 migration of item 4.

**Amended 2026-11-22 by [ADR-0225](0225-the-fixed-point-is-held-with-the-checks-it-cannot-replace-and-the-frozen-seed-keeps-running.md).** A hop is forced not only by a language feature the seed lacks: each hop records the substrate revision it links, and a change to the image format version or to the native helper ABI also forces one. The compiler of record before the change is retained with its substrate revision and builds the compiler after it. A language change after the freeze is likewise a hop: the previous compiler of record builds the next, and the chain from the seed grows by one recorded step.
