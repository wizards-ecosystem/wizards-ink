# ADR-0097: The Ordered Hash Containers Share One Representation

- Status: accepted
- Date: 2026-08-30
- Amends: [ADR-0095](0095-removing-a-map-entry-is-constant-time.md),
  [ADR-0067](0067-set-and-deque.md)

## Problem

[ADR-0095](0095-removing-a-map-entry-is-constant-time.md) made removing a map entry
amortized O(1) and left two holes of the same shape. Its title and a sentence in the type
chapter used the imprecise shorthand "constant time"; this record corrects the contract to
the amortized bound its compaction algorithm actually provides.

**`Set.remove` is linear, and worse than the `Map<T, Bool>` it was introduced to
replace.** `WzSet` kept a dense `Vec` of elements beside a `HashSet` index, so removal had
no position to work from: it scanned every element to find one, then shifted the tail.
[ADR-0067](0067-set-and-deque.md) added `Set` so that a visited set or a sliding window
would stop being written `Map<T, Bool>`, and [spec/03](../spec/03-types.md) gives `Deque`
an amortized O(1) contract while giving `Set` none. A sliding window of 20,000 add/remove
pairs, release build:

| Elements | `Set` | `Map<T, Bool>` |
| ---: | ---: | ---: |
| 1,000 | 77 ms | 21 ms |
| 4,000 | 263 ms | 22 ms |
| 16,000 | 1,014 ms | 31 ms |

The replacement is 33× slower than the thing it replaced, and growing.

**Reading a map's oldest entry walks everything removal left behind.** `first_entry` was
`iter().next()`, a scan from physical position zero, and a tombstone is a physical
position. Eviction retires the frontmost live entry, so the dead prefix in front of the
answer grows by one per operation. Running one compaction cycle (operations == capacity):

| Capacity | `first_entry` | Known key |
| ---: | ---: | ---: |
| 16,000 | 63 ms | 23 ms |
| 32,000 | 187 ms | 47 ms |
| 64,000 | 904 ms | 104 ms |

Removal by a key the caller already holds doubles with the size. `first_entry` quadruples.
The LRU cache in the [graded catalogue](../../generated/problems/lru_cache.wzi) is the
workload `first_entry` was added for, and it was still quadratic.

Both are ADR-0095's own criterion for a language problem rather than an implementation
one: the author writes the obvious thing, reads an ordinary hash container's contract into
it, and gets a quadratic program with no diagnostic and no note in the chapter.

## Decision

**`Set` takes the `Map`'s representation, and both keep a monotone cursor to their oldest
live position.**

- `WzSet` becomes `Vec<Option<MapKey>>` plus a `HashMap<MapKey, usize>` index and a live
  count — the map's representation with the value column removed. Removal takes the
  element out of the index and writes a tombstone in place, and **compaction runs when the
  dead outnumber the live**, exactly as the map's does.
- **The `for` protocol's advance step applies to both.** `iter_len` answers with the
  physical length and the cursor moves to the next live position before the element is
  read. The compiler emits the step for a `Map` or a `Set` and for nothing else.
- Both containers keep a **`front` cursor**: every physical position below it is dead. A
  removal at `front` walks it forward, compaction resets it to zero, and `first_entry`
  and iteration both start from it. Each position is crossed at most once between
  compactions, so the oldest entry is amortized O(1).

**Every observable rule is unchanged.** Insertion order is what
[spec/03](../spec/03-types.md) already guarantees for both: adding an existing element
does not move it, and removing and reinserting moves it to the end. `len`, `contains`,
`union`, `intersect`, `difference`, equality, hashing and `Show` see live entries only.

**The cost is stated rather than hidden.** [spec/03](../spec/03-types.md) now gives `Set`
the contract it always needed, and gives both containers the memory note the tombstone
buys: a container that has removed most of its entries occupies about twice what its live
entries need until the next compaction.

## Measured

Same workloads, same machine, release build.

| Elements | `Set` before | `Set` after | `Map<T, Bool>` |
| ---: | ---: | ---: | ---: |
| 1,000 | 77 ms | 20 ms | 21 ms |
| 4,000 | 263 ms | 23 ms | 23 ms |
| 16,000 | 1,014 ms | 30 ms | 32 ms |

| Capacity | `first_entry` before | after | Known key |
| ---: | ---: | ---: | ---: |
| 16,000 | 63 ms | 32 ms | 26 ms |
| 32,000 | 187 ms | 69 ms | 50 ms |
| 64,000 | 904 ms | 144 ms | 123 ms |

`Set` now matches the `Map<T, Bool>` it replaced rather than losing to it, and the oldest
entry tracks removal by a known key instead of quadrupling against it.

## Rationale

The set half is ADR-0095's argument unchanged, and that is the point: two containers with
the same guarantee, the same iteration order and the same trap should not have two
representations. Sharing one is the project's own rule — if two constructs are secretly
one, ship one — and it means a reader learns the tombstone once. The alternatives are the
ones ADR-0095 already weighed and rejected for the map, and nothing about a set changes
their answers: a doubly-linked set pays two pointers per element against a copy-on-write
value, and swap-removal buys O(1) by giving up the insertion order that
[ADR-0030](0030-deterministic-simulation.md) and every golden test depend on.

The cost the set half pays is that a `for` over a `Set` now carries the advance step, so it
does not reach the native tier, exactly as a `for` over a `Map` does not. That is the right
trade at this size: iterating a set is linear whatever executes it, while removing from one
was quadratic in the size of the set.

The cursor is worth separating from the one ADR-0095 rejected, because they look alike and
are not. That record refused **caching a logical-to-physical iteration cursor**, on the
ground that two loops over the same map interleave and a nested loop would reset the outer
loop's position — turning the case the record exists to fix back into a quadratic one. The
position belongs to the loop, and it still does. `front` is not a position in an
iteration: it is an invariant of the container, maintained by removal, monotone between
compactions, and read by every caller rather than owned by one. Interleaved loops cannot
disturb it because no loop writes it. It also cannot overshoot — it only ever steps over a
position that is already dead — so a stale cursor could make iteration slower and can never
make it wrong.

## Revisit if

A program's working set is dominated by sets or maps that have removed most of their
entries and the doubled physical length is the measured problem — the same trigger
ADR-0095 records, with the same answer: a lower compaction threshold, chosen against a
measurement. A `for` over a `Set` becoming hot enough that the advance step is measurable
is answered by emitting a specialized loop for a container with no tombstones, not by
removing the advance.
