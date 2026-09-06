# Adversarial audit — 2026-08-30: ordered containers and catalogue drift

> **Archived 2026-09-06.** A closed audit, kept for the trail. Its findings, schedules and next
> steps describe the state it examined and are not live instructions; the facts it settled
> are owned by the records it names, by [STATUS.md](../../../STATUS.md) and by the
> [roadmap](../../../ROADMAP.md). Start from the [documentation map](../../README.md).

An adversarial pass over the implemented tree, run the day after the
[pre-bootstrap handoff](pre-bootstrap-handoff-2026-08-29.md) closed. It found two
complexity defects in the ordered containers and one class of rot in the evidence
corpus. All three are fixed; what is left is written down below rather than left to be
rediscovered.

ADRs and normative specs remain authoritative. This records evidence and state.

## State

`cargo fmt --all --check`, `cargo clippy --all-targets -- -D warnings`, and
`cargo test --workspace` are clean at 52 test binaries, exit 0.

Two build notes, both of which cost time here:

- The [pre-bootstrap handoff](pre-bootstrap-handoff-2026-08-29.md)'s warning holds:
  `cargo test --workspace` at full parallelism exhausts memory on this machine. `-j 2`
  throughout.
- `cmd 2>&1 | tail` in a shell reports `tail`'s exit code, not cargo's. Two apparent
  clean runs here were failures. Redirect to a file and test `$?`, or read
  `${PIPESTATUS[0]}` in the same command.

## What was found and fixed

### 1. `Set.remove` was O(n), and lost to the `Map<T, Bool>` it replaced

`WzSet` kept a dense `Vec` of elements beside a `HashSet` index. The index carried no
positions, so removal scanned every element to find one and then shifted the tail.
[ADR-0067](../../decisions/0067-set-and-deque.md) added `Set` precisely so a visited set or a
sliding window would stop being written `Map<T, Bool>`, and the replacement was
asymptotically worse than the thing it replaced. A sliding window of 20,000 add/remove
pairs, release build: 77/263/1014 ms at 1k/4k/16k elements against a flat 21/22/31 ms for
`Map<T, Bool>`. 33× at 16k and growing.

This is [ADR-0095](../../decisions/0095-removing-a-map-entry-is-constant-time.md)'s own
criterion for a language problem rather than an implementation one: the author writes
`seen.remove(x)`, reads an ordinary hash set's contract into it, and gets a quadratic
program with no diagnostic. [spec/03](../../spec/03-types.md) gave `Deque` an amortized O(1)
contract and gave `Set` none, so there was nothing to read either.

### 2. `Map.first_entry` walked everything removal left behind

`first_entry` was `iter().next()` — a scan from physical position zero — and a tombstone
is a physical position. Eviction retires the frontmost live entry, so the dead prefix in
front of the answer grew by one per operation, and compaction only fires once the dead
outnumber the live. Running one compaction cycle (operations == capacity), the workload
`first_entry` was added for was quadratic: 63/187/904 ms at 16k/32k/64k, where removal by
a key the caller already holds was 23/47/104. Removal doubles with the size;
`first_entry` quadrupled.

Both closed by
[ADR-0097](../../decisions/0097-the-ordered-containers-share-one-representation.md): `Set`
takes the `Map`'s tombstoned representation, the `for` protocol's advance step now covers
both containers, and both keep a monotone `front` cursor below which every position is
dead. After: `Set` matches `Map<T, Bool>` (20/23/30 ms), and `first_entry` tracks
known-key removal (32/69/144 ms) instead of quadrupling against it.

The cursor is deliberately not the one ADR-0095 rejected, and ADR-0097 argues the
distinction at length because the two look alike. That record refused a cached
*logical-to-physical iteration* cursor, because interleaved loops would reset each
other's position. `front` is an invariant of the container, written only by removal,
monotone between compactions, and read by everyone — no loop writes it, so no loop can
disturb it, and it cannot overshoot because it only ever steps over an already-dead
position.

Pinned by `the_oldest_entry_costs_nothing_to_find` and
`a_set_compacts_once_the_dead_outnumber_the_live` in
[interp/value.rs](../../../crates/wizc/src/interp/value.rs), and by the both-backend fixture
`a_tombstoned_container_keeps_its_order`.

**Known cost, accepted:** a `for` over a `Set` now carries the advance step, so like a
`for` over a `Map` it does not reach the native tier. ADR-0097 defends the trade.

### 3. The graded catalogue was arguing for surface that already shipped

[ADR-0068](../../decisions/0068-leetcode-evidence.md) makes
[generated/problems/](../../../generated/problems/) an evidence source that feeds decisions.
ADR-0089 through ADR-0096 landed `filled`, `concat`, `repeat`, `insertion_point`,
`sorted`, `min`/`max` over a `List`, `first_entry`, `Heap`, `is_ascii_*`,
`code_point`/`character`, `index_of` and `raw` strings — and closed no catalogue record.
Eleven of the seventeen records carrying findings were arguing for surface a probe program
confirmed already exists.

Twelve solutions were rewritten against the current surface and their records regraded.
A later structural re-review replaced two concise rewrites whose whole-value copies violated
their recorded bounds; the table describes the final forms:

| Record | Was | Now |
| --- | --- | --- |
| `coin_change`, `word_break` | three-line push loop per DP table | `filled(count:, value:)`, python grade `worse` → `comparable` |
| `inorder_traversal` | recursively concatenate completed walks | one `inout` accumulator, `worse` → `comparable` |
| `decode_string` | return and repeat a completed string at every nesting level | one output accumulator with segment-bounded repetition, `worse` → `comparable` |
| `kth_largest` | 40 lines of hand-written binary heap | prelude `Heap`, `worse` → `comparable`/`better` |
| `longest_increasing_subsequence` | hand-written lower-bound loop | `insertion_point`, `worse` → `comparable` |
| `valid_parentheses` | every brace doubled, including in tests | `raw"{"`, `worse` → `comparable` |
| `lru_cache` | iterate-and-break for the oldest key; graded `bound: misses` | `first_entry`; **`meets`**, once ADR-0097 made it true |
| `palindrome`, `string_to_integer`, `basic_calculator` | hand-written classifiers, `parse_int` as a digit test | `is_ascii_*` and `code_point` |
| `group_anagrams` | hand-rolled sorted key *and* grouped insert | `sorted()`; the grouped insert stays open |

`lru_cache` is the one worth noticing: it was graded a bound **miss** on a complexity claim
that ADR-0095 had already refuted, and regrading it honestly required fixing defect 2
first, because until then the claim was still true for a different reason.

Findings that survived, correctly: `counting_bits` (bitwise are named functions;
self-referential append is refused by exclusivity — both verified still true),
`number_of_islands` (the reference's O(min(m,n)) space needs writing into the grid),
`sliding_window_maximum` (pop-while-predicate is five lines), `validate_bst` (chained
comparisons and `int_max` were refused by ADR-0094 on purpose), `group_anagrams` and
`string_to_integer` in their narrowed form.

## Continuation resolution

Every concrete item left by this handoff was resolved or disproved in the continuation
audit. The diagnoses below remain useful because they state the failure modes the new
gates prevent.

### A. The catalogue gate could not detect a stale finding — **closed by ADR-0098**

[ADR-0098](../../decisions/0098-catalogue-findings-carry-executable-claim-checks.md) made
every finding carry an executable compiler claim. Schema-2 records use inventory absence,
diagnostic rejection, or a checked complexity witness as appropriate; the gate refuses a
claim that no longer holds and names the record. All 36 records satisfy the schema and all
solutions still run on both backends.

### B. The inventory advertised an uncallable `len(String)` — **closed by ADR-0104**

[ADR-0104](../../decisions/0104-unreleased-semantics-need-no-migration-epoch.md) establishes
that unreleased behavior needs no compatibility epoch. `String.len()` now directly counts
Unicode scalar values on both backends, `byte_count()` remains the byte operation, the
obsolete migration refusal is gone, and the inventory and spec describe callable surface.
Bracket indexing and slicing remain refused so a character count is not mistaken for a
byte offset.

### C. `wzi fmt` wrote asymmetric conditionals — **closed by ADR-0108**

[ADR-0108](../../decisions/0108-a-conditional-has-one-layout.md) gives an entire
`if`/`else if`/`else` chain one layout group. Every branch stays inline only when the whole
chain fits; otherwise every branch is multiline. The fix covers width-driven breaks as
well as comments and multi-statement branches, which the earlier hard-break-only repair
missed. The formatter corpus, syntax-identity, comment, width, and idempotence properties
all pass.

### D. `MapKey` appeared to drop recursively — **disproved**

`MapKey` uses a flat arena rather than recursively owned child values. A dedicated
512-KiB-stack probe builds and drops a 25,000-level nested key without overflow. Conversion,
comparison, hashing, rendering, and destruction now all have explicit deep-key evidence;
no recursive-drop fix was warranted.

### E. The catalogue has 36 executable records — **gate strengthened**

The catalogue remains 36 problems, but every finding is now executable under ADR-0098 and
every current solution passes both backends. Category depth is an ongoing evidence-quality
question rather than an unguarded correctness blocker; new records enter through the same
claim gate instead of adding prose that can silently stale.

### F. Complexity review hid whole-value copies — **three solutions repaired**

The executable gate correctly checks that a `meets` record names the same bounds as its
reference. It cannot establish that the source actually has those bounds. A second
line-by-line cost expansion found three false time claims:

- `inorder_traversal` concatenated completed recursive results. On a right spine, each
  return copied the remaining traversal again, making the recorded O(n) walk O(n²). It now
  appends directly into one accumulator.
- `number_of_islands` called `chars()` for a neighboring row inside the flood loop. Since
  `chars()` materializes the whole row, the recorded O(m n) traversal could take O(m n²).
  It now materializes every row once before the flood.
- `decode_string` joined and returned a completed body at every recursive level. A deep
  chain of count-one groups repeatedly copied the same decoded text. It now decodes into
  one output accumulator and repeats only the segment produced by the current group.

The retained tests add adversarial spines, ragged grids, deep nesting, slow reference
models, and cross-backend comparisons. They protect behavior, while the bound still rests
on structural review. That review must expand the cost of every whole-value operation and
multiply it by its enclosing loops, recursion shape, and produced-output size; a convenient
library operation is not evidence that an algorithm kept its bound.

## Method note

The two container defects were found by writing the workload down and timing it, not by
reading the code — the code looks right, and `iter().next()` reads as O(1) until you
remember what a tombstone is. Both benchmarks are three dozen lines of Wizzy using
`std.time`; neither is checked in, because
[benchmarks/memory](../../../benchmarks/memory/README.md) is the place for a retained record
and these were exploratory. If the container costs are ever revisited, the shape to
reproduce is in ADR-0097's Measured section: hold operations equal to capacity so exactly
one compaction cycle runs, and compare against removal by a key the caller already holds.
