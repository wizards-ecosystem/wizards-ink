# Pre-bootstrap handoff — 2026-08-29, closed 2026-08-30

> **Archived 2026-09-06.** A historical handoff, kept for the trail. Its findings, schedules and next
> steps describe the state it examined and are not live instructions; the facts it settled
> are owned by the records it names, by [STATUS.md](../../../STATUS.md) and by the
> [roadmap](../../../ROADMAP.md). Start from the [documentation map](../../README.md).

Where the tree stands after closing the
[pre-bootstrap readiness](pre-bootstrap-readiness-2026-08-29.md) audit's four remaining
items and every one of its friction findings that this project intends to take. ADRs and
normative specs remain authoritative; this records state and sequence.

## State

Clean at `0cfff66`. `cargo fmt --all --check`, `cargo clippy --all-targets -- -D warnings`,
and `cargo test --workspace` all pass; the ignored self-hosting rehearsal gate passes on
both backends, the release build and the release-CLI corpus checks pass, and every new
behaviour is pinned by a both-backend `agree`/`run_both` fixture.

**Build note that cost time and will again**: `cargo test --workspace` at full parallelism
exhausted memory on this machine and left the incremental cache corrupted, reporting
`STATUS_DLL_INIT_FAILED` and "only metadata stub found for `rlib` dependency" against
unrelated files. `cargo clean -p wizc -p wzi` then `-j 2` recovers it. The errors look like
a broken tree and are not one.

## What landed

Eight records, each with its implementation, spec reconciliation, and fixtures.

| Record | What it decides |
| --- | --- |
| [0089](../../decisions/0089-characters-convert-to-code-points.md) | `code_point` and `character` cross between a character and its number |
| [0090](../../decisions/0090-integer-arithmetic-answers-on-request.md) | every trapping numeric operation has a `checked_` partner |
| [0091](../../decisions/0091-raw-strings-are-a-word-prefix.md) | `raw` before a quote turns off escapes and holes |
| [0092](../../decisions/0092-dot-calls-reach-the-type-s-home-module.md) | a dot-call reaches the receiver type's home module |
| [0093](../../decisions/0093-an-import-may-name-a-type.md) | an import may name a type, which brings its variants into scope |
| [0094](../../decisions/0094-the-evidence-gated-collection-surface-lands.md) | the evidence-gated collection surface lands, `Heap` included |
| [0095](../../decisions/0095-removing-a-map-entry-is-constant-time.md) | removing a map entry is constant time; a tombstone holds the order |
| [0096](../../decisions/0096-a-leading-operator-continues-its-line.md) | a leading operator continues its line, and `wzi fmt` writes that form |

Plus two defect fixes with no record of their own, because the law already decided both.
A frame that panics never writes an `inout` back, so it owns what it took and its cleanup
closes it (`[R-CALL]` step 6); before that, a panic in a callee holding a linear `inout`
leaked it in both frames. And a hole the parser cannot read as an expression is reported
once at its brace, which is what
[ADR-0047](../../decisions/0047-diagnostics-are-answerable.md) asks for and what seven
cascading errors were not.

Three consequences worth knowing before reading the diff. A function that borrows a linear
value now carries its `close`'s authority, which is the rule an owned linear parameter has
always had; two corpus functions and two fixtures gained `uses io`. `filled` is Wizzy
source in the prelude rather than a primitive, because only a Wizzy function carries the
labels that make `filled(count: 5, value: 0)` readable. And the map's oldest entry is
`first_entry`, not `first`: taking a common word from every program that will ever be
written needs more than one record behind it.

## What the audit left, and how each was taken

All three were taken on 2026-08-30. What follows records what each decided rather than what
it would have to, so a later session reading this does not redesign them.

### 1. `Map.remove` was O(n) — closed by [ADR-0095](../../decisions/0095-removing-a-map-entry-is-constant-time.md)

A removal now takes the key out of the index and writes a tombstone in place, so every
other entry keeps its position, and compaction runs when the dead outnumber the live. That
is CPython's dict, and the `for` protocol carries the cost: a map's positions are physical,
so the loop advances past tombstones before it reads, and the VM emits that step only for a
map. Maps never reach the native tier, whose `iter_len` already falls back, so it was
untouched. Front removal at 20,000 operations went from 249/719/2753 ms at 4k/8k/16k
entries to 60/68/85, and stays flat at 93 ms for 32k.

### 2. Line continuation — closed by [ADR-0096](../../decisions/0096-a-leading-operator-continues-its-line.md)

A line beginning with an operator that cannot begin an expression continues the one before
it, and `wzi fmt` writes that form. `..` and `..=` are excluded because `..` opens a
rest-pattern; `-` needed no exception, because the whitespace rule already tells a flush
negation from a spaced subtraction. The formatter half was the real fork and the corpus
settled it: exactly one line in the tree wrapped on a binary operator. `continues_before`
now takes the flushness it needs, so the REPL asks the parser's question rather than
keeping a second copy of the answer.

### 3. The interpolation-hole cascade — closed against [ADR-0047](../../decisions/0047-diagnostics-are-answerable.md)

A hole the parser cannot read as an expression is one `error[unparsed-hole]` at its brace,
with a fix-it that doubles both. The recovery skips to the hole's own close, counting
nested holes because the lexer already matched them, and the lexical complaints about the
skipped text are dropped, since the reading that produced them has been retracted. The
seven-error reproduction is one error.

The condition is that the parser never reached the hole's close, which is narrower than the
first attempt. A hole it *did* reach is an expression with a mistake in it, and
`reserved-word` or `expected-expression` there is the better message. The fixture pinning
`spec(where: 1)` inside a hole is what caught the broader condition; it is worth knowing
about before touching this again.

### 4. Deliberately not taken

Recorded here so they are not rediscovered as gaps. Each is refused with its reason in
[ADR-0094](../../decisions/0094-the-evidence-gated-collection-surface-lands.md): the map entry
API behind a grouped insert, chained comparisons, `int_max` as a sentinel, a sorted `Map`
or `Set`, and `digit_value`. The grouped insert is the only recorded finding this tranche
leaves open, and it stays open because closing it needs either an entry object or `inout`
through an `Option`, and neither has a spelling that fits a language where `m[k]` already
answers with an `Option`.

## The boundary

Nothing here blocks starting the v0.4 self-hosted compiler. The
[ROADMAP](../../../ROADMAP.md)'s own gate is the memory model and syntax being closed and
stable through one full version, and syntax moved three times across these two days
([0091](../../decisions/0091-raw-strings-are-a-word-prefix.md),
[0093](../../decisions/0093-an-import-may-name-a-type.md),
[0096](../../decisions/0096-a-leading-operator-continues-its-line.md)). Weighing that gate is
the decision the bootstrap starts from, and it is the one thing here that is a judgement
rather than a finding.
