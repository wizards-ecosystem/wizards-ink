# ADR-0095: Removing a Map Entry Is Constant Time

- Status: accepted
- Date: 2026-08-30
- Amends: [ADR-0018](0018-research-pass-refinements.md) (the `Map` representation),
  [ADR-0010](0010-memory-optimized-rc.md)

## Problem

`Map.remove` is linear in the map's size, and nothing in the language says so.

`WzMap` is a `Vec` of entries in insertion order plus a `HashMap` index from key to
position. Removal does `Vec::remove`, which shifts the tail, and then **walks every entry
of the index** to decrement the positions above the hole. Measured at a fixed 20,000
operations:

| Entries | Time |
| ---: | ---: |
| 4,000 | 249 ms |
| 8,000 | 719 ms |
| 16,000 | 2,753 ms |

A scoped symbol table inserts and retracts constantly, so a compiler written in Wizzy is
silently quadratic in the size of its scopes. The
[pre-bootstrap readiness report](../research/archive/pre-bootstrap-readiness-2026-08-29.md) ranks
this among the worst friction it found, and adds the part that makes it a language problem
rather than an implementation one: **no amount of careful Wizzy reveals it**. The author
writes `table.remove(name)`, reads a hash map's ordinary contract into it, and gets a
quadratic program with no diagnostic and no note in the chapter.

A targeted repair was tried and reverted. Re-indexing only the suffix behind the hole is
much faster when the last key leaves, which is what a scope leaving a symbol table does,
but much slower for a front removal, because each entry then costs a hash lookup where the
old full-index walk costs a pointer step. It moves the cost rather than removing it.

The constraint that makes this a decision rather than a patch is the `for` protocol.
[spec/03](../spec/03-types.md) guarantees insertion-order iteration on every backend, and
the protocol is index-based: `iter_len` gives a trip count and `iter_element(value, at)`
answers by logical position. Constant-time removal from the middle of an ordered sequence
is incompatible with O(1) access by logical position, so one of the two has to give.

## Decision

**A removed entry leaves a tombstone, and the iteration protocol advances past it.**

- `WzMap`'s entries become `Vec<Option<(MapKey, Value)>>` with a **live count**. Removal
  takes the key out of the index and writes `None` in place, leaving **every other entry's
  position untouched**. The index walk disappears and removal is O(1).
- `len()` reports the live count. `entries.len()` is the *physical* length and is not
  observable from Wizzy.
- **Compaction runs when the dead outnumber the live**, which bounds the physical length at
  about twice the live count, makes removal amortized O(1), and bounds iteration's
  over-count at 2x.
- **The `for` protocol gains one step.** `iter_len` answers with the physical length, and a
  new advance step moves the cursor to the next live position before the element is read.
  For every other iterable the advance is the identity, and the compiler emits it only when
  the iterable is a `Map`, so no other loop pays for it.

**Every observable rule is unchanged.** Insertion order is exactly what
[spec/03](../spec/03-types.md) already guarantees: updating a key keeps its position, and
removing and reinserting moves it to the end. Iteration is still linear in the live count.
`keys`, `values`, `first_entry`, equality, hashing, and `Show` see live entries only.

**The cost is stated rather than hidden**: a removed entry holds its slot until the next
compaction, so a map that has removed most of its entries can occupy about twice the memory
its live entries need, and the key and value in a tombstone are dropped immediately rather
than held.

## Measured

The same shape as the table above, on the release build: a map of *n* entries, then 20,000
insert-and-remove pairs retiring the oldest key each time, which is the front removal the
reverted repair was worst at.

| Entries | Before | After |
| ---: | ---: | ---: |
| 4,000 | 249 ms | 60 ms |
| 8,000 | 719 ms | 68 ms |
| 16,000 | 2,753 ms | 85 ms |
| 32,000 | — | 93 ms |

The point is the shape rather than the ratio. The cost stops growing with the entry count,
and what remains growing is building the initial map, not retiring from it.

## Rationale

This is CPython's dict, which is the most-deployed insertion-ordered map there is and was
built against this exact problem: a compact entries array, an index that survives deletion,
a dummy marker, a live count separate from the physical one, and iteration that walks
physical positions skipping holes. Ruby's hash took the same shape. Choosing a design with
that much deployment behind it is worth more here than a novel one, because the property at
stake is a performance guarantee under adversarial insert/remove sequences, which is where
novel designs fail quietly.

The alternative representations were both worse for reasons that are about this language
rather than about maps in general.

**A doubly-linked hash map** (Java's `LinkedHashMap`) gives O(1) removal without
tombstones, and pays two pointers per entry forever plus a pointer chase per iteration
step. Wizzy's `Map` is a value with copy-on-write, so every copy would copy the links, and
[ADR-0010](0010-memory-optimized-rc.md)'s reuse analysis works better on a flat array than
on a linked structure.

**Swap-removal**, moving the last entry into the hole, is the cheapest possible fix and
costs the insertion-order guarantee. That guarantee is not a convenience:
[ADR-0030](0030-deterministic-simulation.md)'s deterministic simulation and every golden
test in the corpus depend on iteration order being identical across the interpreter, the
VM, Wasm and native, and insertion order is the only order that is by construction.

Changing the protocol rather than compacting on iteration is the part worth defending.
Compaction needs `&mut`, and the loop holds a shared value, so compacting at the top of a
loop would copy a shared map to mutate it. Caching a logical-to-physical cursor inside the
map instead was rejected because two loops over the same map interleave: a nested loop
resets the outer loop's cursor at every step, which turns the exact case this decision
exists to fix back into a quadratic one. The position belongs to the loop, which is where
the protocol already keeps it.

## Revisit if

A program's working set is dominated by maps that have removed most of their entries and
the doubled physical length is the measured problem. The answer is a lower compaction
threshold, which trades removal's constant factor against memory and needs a measurement to
choose. Iteration over a map becoming hot enough that the advance step is measurable would
be answered by emitting a specialized loop for a map with no tombstones, not by removing
the advance.
