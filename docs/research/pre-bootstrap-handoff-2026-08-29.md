# Pre-bootstrap handoff — 2026-08-29

Where the tree stands after closing the
[pre-bootstrap readiness](pre-bootstrap-readiness-2026-08-29.md) audit's four remaining
items and five of its six friction findings, and what the next session picks up. ADRs and
normative specs remain authoritative; this records state and sequence.

## State

Clean at `4d8f245`. `cargo fmt --all --check`, `cargo clippy --all-targets -- -D warnings`,
and `cargo test --workspace` all pass; the ignored self-hosting rehearsal gate passes on
both backends, the release build and the release-CLI corpus checks pass, and every new
behaviour is pinned by a both-backend `agree`/`run_both` fixture.

**Build note that cost time and will again**: `cargo test --workspace` at full parallelism
exhausted memory on this machine and left the incremental cache corrupted, reporting
`STATUS_DLL_INIT_FAILED` and "only metadata stub found for `rlib` dependency" against
unrelated files. `cargo clean -p wizc -p wzi` then `-j 2` recovers it. The errors look like
a broken tree and are not one.

## What landed

Six records, each with its implementation, spec reconciliation, and fixtures.

| Record | What it decides |
| --- | --- |
| [0089](../decisions/0089-characters-convert-to-code-points.md) | `code_point` and `character` cross between a character and its number |
| [0090](../decisions/0090-integer-arithmetic-answers-on-request.md) | every trapping numeric operation has a `checked_` partner |
| [0091](../decisions/0091-raw-strings-are-a-word-prefix.md) | `raw` before a quote turns off escapes and holes |
| [0092](../decisions/0092-dot-calls-reach-the-type-s-home-module.md) | a dot-call reaches the receiver type's home module |
| [0093](../decisions/0093-an-import-may-name-a-type.md) | an import may name a type, which brings its variants into scope |
| [0094](../decisions/0094-the-evidence-gated-collection-surface-lands.md) | the evidence-gated collection surface lands, `Heap` included |

Plus one defect fix with no record of its own, because the Core relation already decided
it: a frame that panics never writes an `inout` back, so it owns what it took and its
cleanup closes it (`[R-CALL]` step 6). Before that, a panic in a callee holding a linear
`inout` leaked it in both frames.

Two consequences worth knowing before reading the diff. A function that borrows a linear
value now carries its `close`'s authority, which is the rule an owned linear parameter has
always had; two corpus functions and two fixtures gained `uses io`. And `filled` is Wizzy
source in the prelude rather than a primitive, because only a Wizzy function carries the
labels that make `filled(count: 5, value: 0)` readable.

## What is left, in the order to take it

### 1. `Map.remove` is O(n) — designed, not written

The one remaining item from the audit's friction ranking that needs an ADR. The design is
settled and researched; what is missing is the record and the code.

`WzMap` is `entries: Vec<(MapKey, Value)>` plus `index: HashMap<MapKey, usize>`, and
[value.rs](../../crates/wizc/src/interp/value.rs)'s `remove` does `Vec::remove` and then
walks **every** index entry to decrement the positions above the hole. Measured at a fixed
20,000 operations: 249 ms at 4,000 entries, 719 ms at 8,000, 2,753 ms at 16,000. A scoped
symbol table is silently quadratic, which is exactly what a self-hosted compiler builds.

**The design is CPython's dict**, which is the most-deployed insertion-ordered map there
is and solves this exact problem:

- `entries` becomes `Vec<Option<(MapKey, Value)>>`. Removal drops the key from `index` and
  writes a tombstone, leaving **every other entry's position untouched**, so removal is
  O(1) and the index walk disappears.
- A `live` count is what `len()` reports; `entries.len()` is the physical length.
- Compaction runs when the dead outnumber the live, which bounds the physical length at
  about twice the live count and keeps removal amortized O(1).
- **The `for` protocol has to skip holes.** Today `iter_len(value)` gives a trip count and
  `iter_element(value, at)` indexes by logical position. The smallest change that works is
  for `iter_len` to return the *physical* length and `iter_element` to answer `Option`,
  with the loop advancing past a `None`. That is CPython's iteration exactly, and it keeps
  iteration linear because compaction bounds the over-count at twice the live entries.

Sites to touch: `WzMap` and `iter_len`/`iter_element`/`take_iter_element` in
[interp/value.rs](../../crates/wizc/src/interp/value.rs); the `LoopState` arm in
[interp/eval/machine.rs](../../crates/wizc/src/interp/eval/machine.rs) around the
`take_iter_element` match; `Op::IterLen` and `Op::IterElem` in
[vm/exec.rs](../../crates/wizc/src/vm/exec.rs); and the `iter_len` extern in
[native.rs](../../crates/wizc/src/native.rs), which needs checking for whether a map ever
reaches the native tier at all.

What the ADR has to answer beyond the mechanism: the insertion-order guarantee in
[spec/03](../spec/03-types.md) must survive verbatim, and the record should state the
memory cost (a tombstone slot until compaction) rather than leave it implied.

### 2. Line continuation for a leading binary operator

[ADR-0053](../decisions/0053-line-continuation.md) accepts a leading `.` and `?.` and
argues at length that leading is the form the whole field migrated to. Binary operators do
not get it: a line beginning with `&& b` is `expected-expression`, and `wzi fmt` wraps a
long boolean chain with a **trailing** `&&`. So the chapter's own reasoning does not reach
the operators it argues about, and one catalogue record names the friction.

The extension is mechanical and safe. A line beginning with an operator that cannot begin
an expression continues the line before it, and `-`, `!` and `&` are already separated by
[spec/01](../spec/01-lexical.md)'s whitespace rule: `-c` flush is a prefix operator and
`- c` spaced is binary, with `error[ambiguous-minus]` already teaching the difference. Only
programs that are errors today would change meaning, so it cannot break a valid program.

The genuine fork is the formatter. Accepting leading while `wzi fmt` keeps writing trailing
is ADR-0053's own resolution of the one-spelling tension, applied with the other canonical
choice. Making `wzi fmt` write leading is the position ADR-0053's rationale actually argues
for, and it reopens [ADR-0060](../decisions/0060-formatter-frozen.md)'s freeze and reflows
every wrapped boolean in the corpus. **That is the decision to take first**, before any
code.

### 3. The interpolation-hole cascade

Still open, and still a defect against
[ADR-0047](../decisions/0047-diagnostics-are-answerable.md). An unescaped `{` in an
ordinary interpolating string opens a hole and reports whatever the text inside looks like;
a triple-quoted literal holding four lines of another language draws seven errors from one
brace, including a complaint about semicolons pointing inside the string.

`raw"..."` gives the text most likely to contain a stray brace somewhere else to live, so
this is smaller than it was, but it is not fixed. The shape of a fix was scoped and
deliberately not taken: in [parser.rs](../../crates/wizc/src/syntax/parser.rs)'s
`string_expr`, a hole whose contents fail to parse could report one error at the `HoleOpen`
and skip to the matching `HoleClose`. Two things stopped it. The skip loop does not track
nesting, so an inner hole's closing brace would end the skip early; and the message has to
stay honest for the other reading, where the author meant a hole and typed it wrong.
Something like *"this `{` opens an interpolation hole, and what follows is not an
expression"* with *write a doubled brace if you meant a literal one* as the help answers
both, but it wants designing against real cases rather than the one reproduction.

### 4. Deliberately not taken

Recorded here so they are not rediscovered as gaps. Each is refused with its reason in
[ADR-0094](../decisions/0094-the-evidence-gated-collection-surface-lands.md): the map entry
API behind a grouped insert, chained comparisons, `int_max` as a sentinel, a sorted `Map`
or `Set`, and `digit_value`. The grouped insert is the only recorded finding this tranche
leaves open, and it stays open because closing it needs either an entry object or `inout`
through an `Option`, and neither has a spelling that fits a language where `m[k]` already
answers with an `Option`.

## The boundary after that

None of the three open items blocks starting the v0.4 self-hosted compiler; they are the
last of the friction the rehearsal ranked. The [ROADMAP](../../ROADMAP.md)'s own gate is
the memory model and syntax being closed and stable through one full version, and syntax
moved twice today ([0091](../decisions/0091-raw-strings-are-a-word-prefix.md),
[0093](../decisions/0093-an-import-may-name-a-type.md)), which is worth weighing before the
bootstrap starts rather than after.
