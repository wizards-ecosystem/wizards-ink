# Compiler-owned query spine: phase cells, program cell, session roots

- Date: 2026-10-02
- Lifecycle: implementation record
- Status: stage 1 implemented and tested on `lane/spine` from base `ff3358c`; stages 2 to 4
  follow in this record as they land

This record carries [ADR-0143](../decisions/0143-the-compiler-owns-its-incremental-state.md)
from its first two migration steps, which landed on 2026-09-22 and 2026-09-23 (their
evidence is the [proposal's row](README.md#current-records) in the research index), to the
end of its migration order: the lex, parse, lower and analyze cells, the whole-program check
cell, `Session`'s active and spare roots, scoped roots for one-shot users, Salsa's removal,
and the retained-state plateau that
[G-024](../../ROADMAP.md#m1-foundation-repair-and-the-final-pre-baseline-surface) requires.
It lands in four stages, each a complete step; each section below states what one stage
changed, what tests it, and what it leaves for the next.

## Terms

- A *record* is one entry in a database arena: a text, a *source version* (a canonical file
  and its exact text), a *module version* (a name, the path spelling it was named by, a
  source version and whether it is the prelude), a *program version* (its modules in order,
  its entry and its implicit prelude), an analysis role, or a root. A record has an *owner
  count*; when the count reaches zero the record is released, its slot goes to the arena's
  free list, and its generation advances, so an old handle to the slot is stale.
- A *handle* is a slot and a generation. It is the only identity a record has, and a stale
  handle refuses with `compiler-invalidated`.
- A *cell* is a fixed slot in a record that holds one published phase result: three per
  source version (lex, parse, lower) and one per module version (analyze). A cell lives and
  dies with its record.
- A *root* owns records. Every request owns one root per database it touches, released
  when the last clone of the request is dropped.
- The *ledger* is a request's account of the phase results it has paid for, per analysis
  role. A request pays for a result once per role, whether it computed the result or found
  it published, so its bill does not depend on what the database already held.

## Stage 1: the frontend phases publish into cells

**What changed** (`implemented`). The four frontend phases no longer have Salsa memos.
`phase::phase` answers a phase key from the request's ledger, then from the key's cell,
and otherwise runs a miss:

1. The key's records are already owned: the operation admitted its inputs under the
   request's root before it began, and the dependencies are the results of the child
   phases, held by the miss while it runs. The text the phase reads is resolved from the
   source record and the store lease is returned before any work.
2. `PhaseMeter::begin` opens the ledger entry and admits the publication before the work:
   one logical node for the result's shell, one unit for its retirement, one for the cell's
   reference to it and one for the record's revalidation.
3. The phase's work runs with no store lease and no ledger lease held.
4. `finish` polls the request, then leases the store, revalidates that the record is live
   and its cell empty, and polls again under that lease.
5. It writes the result into the cell, an infallible move into a slot the record already
   has, and returns the lease. The request then admits the result to its ledger exactly as
   it admits a published result it found.

A failure, cancellation or panic before step 5 leaves the cell empty. A refusal at the
ledger admission after step 5 fails the request but leaves the complete result published,
paid for in full by that request; the next request replays its bill and recomputes nothing.

A result no longer owns the records its key names. Before this stage each result carried a
`PhaseOwner` that held its source and module records, which kept the keys of Salsa's memos
valid between requests. With the result inside its record, that owner would make the record
own itself, so it is gone, and so is the store call that took it.

Between requests something has to own the records whose cells a session reuses. In this
stage that is the whole-program check memo, which Salsa still keeps: it now holds one owner
reference to the program record it checked, and through it the module and source records
whose analyses it read. Salsa replaces a check memo when an input it read changes and keeps
the replaced memo until its next revision, so between operations a session's arenas hold
the active and spare programs and at most one replaced one. Stage 2 moves that ownership to
the session's roots and removes the memo.

**What it costs.** Every changed bill is derived term by term in the test that pins it.

| Bill | Before | Stage 1 | Derivation |
| --- | --- | --- | --- |
| A phase's publication, admitted at begin | 2 work (retaining the key's source) or 4 (module and source) | 3 work and 64 storage for every phase | the result's shell (one node) and its retirement, the cell's reference, the record's revalidation |
| Reading a source phase's text | free, from the Salsa input | 2 work | the source record's resolution and its text's |
| Lexing and parsing an empty source (`PARSE_DAG`) | 19 work, 960 storage | 25 work, 1,088 storage | 15 work of lexer and parser, plus 5 work and 64 storage per phase |
| Lowering it too (`LOWER_DAG`) | 23 work, 1,088 storage | 32 work, 1,280 storage | 17 work of the three phases, plus 5 work and 64 storage each |
| Analyzing the empty module `empty` (`ANALYZE_EXCLUSIVE`) | 24 work, 214 storage | 23 work, 278 storage | the materialization's 15 work and 214 storage, the publication's 3 work and 64 storage, and the 5 resolutions of the module's texts |
| A warm program check beyond admission | as before | one more unit | the operation records which program record it checks |
| Reading a published cell | none | 2 work | the record's resolution and the retained reference's retirement |

Warm calls that find their result in the request's own ledger cost exactly what they did:
`KNOWN_PHASE_WORK` stays 29 and does not depend on the source's length (`tested` at 0 and
4,096 bytes for `lex`, `lower_source`, `analyze_in` and the program check).

**Query counts.** A count now rises when a cell misses. `crates/wizc/tests/incremental.rs`
and `crates/wizc/tests/queries.rs` pass unchanged, so the cold, no-op, changed, imported and
speculative deltas they pin hold exactly. Records are keyed by content, so two inputs that
read the same file and text are one source version with one set of cells: where Salsa ran a
memo per input, the cells run once. Three unit tests pinned the per-input behaviour and now
pin the shared one: an input whose prelude origin is removed reads the analysis of the
ordinary module it now equals (`changing_the_private_origin_revalidates_an_unchanged_canonical_source`),
a reseeded equal module is a ledger hit rather than a second memo run
(`every_real_module_input_field_selects_its_own_analysis`), and a Salsa memo that reads a
changed input finds the cell an equal input published
(`a_memo_over_a_phase_reruns_on_an_input_change_and_reuses_an_equal_records_cell`).

**Tests** (`tested`: `cargo test -p wizc --lib -- db:: api:: project::`, 326 passed, the
whole library's 1,719 unit tests, and `crates/wizc/tests/incremental.rs`, `queries.rs`,
`resilience.rs` and `retention.rs`).

- Cells: a published cell lives and dies with its record, and a result outlives its record
  without owning it; reading a cell has an exact bill and refuses one unit short; a cell
  publishes once, only into a live record whose module names the key's source, and a stale
  key refuses with `compiler-invalidated`; cancellation or a panic at every boundary of a
  read leaves the cell published and the store whole (`db::accounting::tests`).
- The miss: the exact bill publishes, and a request one unit short of it at any unit of work
  or storage refuses with `compiler-budget-exceeded`; an ordinary failure or a panic inside
  the work leaves the cell empty and the retry publishes; cancellation or a panic while the
  store is leased for a resolution, a text read or the publication publishes nothing and
  returns the store; a refusal after publication leaves the result to the next request,
  which recomputes nothing (`db::phase::tests`).
- Ownership: a record and its cells go with the last request that owned them, and a later
  miss recomputes; the check memo keeps its program, its modules and their eight cells
  alive after the request that checked it (`db::salsa_tests`).
- The retention gate's bounds follow the new owner, the check memo: at most three programs
  between operations and at most four cells per retained version
  (`crates/wizc/tests/retention.rs`). In the fast gate every owner count and the logical
  capacity stayed constant within each workload: three programs, twelve sources and 48
  cells while edits to the ten-module project were prepared, two programs under budget
  refusal, one across whole-session cycles, and 104 sources and 416 cells while the
  102-module project's files cycled.

**Left for later stages.** Salsa still owns the source, module and program inputs, their
revisions, the whole-program check memo and the hidden interner for its
`(Program, Option<ModuleFile>)` arguments. The admission of each input still reads its whole
text on every call, about 5 units of work a byte, as the proposal's row records.
