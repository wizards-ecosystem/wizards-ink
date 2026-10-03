# Compiler-owned query spine: phase cells, program cell, session roots

- Date: 2026-10-02
- Lifecycle: implementation record
- Status: stages 1 and 2 implemented and tested on `lane/spine` from base `ff3358c`; stages
  3 and 4 follow in this record as they land

This record carries [ADR-0143](../decisions/0143-the-compiler-owns-its-incremental-state.md)
from its first two migration steps, which landed on 2026-09-22 and 2026-09-23 (their
evidence is the [proposal's row](README.md#current-records) in the research index), to the
end of its migration order: the lex, parse, lower and analyze cells, the whole-program check
cell, `Session`'s active and spare roots, scoped roots for one-shot users, Salsa's removal,
and the retained-state plateau that
[G-024](../../ROADMAP.md#m1-foundation-repair-and-the-final-pre-baseline-surface) requires.
It lands in four stages; each section below states what one stage changed, what tests it,
and what it leaves for the next. Stages 1 and 2 land as one step, because stage 1's bridge,
a Salsa check memo that owns a program record, ends only when stage 2 removes it.

## Terms

- A *record* is one entry in a database arena: a text, a *source version* (a canonical file
  and its exact text), a *module version* (a name, the path spelling it was named by, a
  source version and whether it is the prelude), a *program version* (its modules in order,
  its entry and its implicit prelude), an analysis role, or a root. A record has an *owner
  count*; when the count reaches zero the record is released, its slot goes to the arena's
  free list, and its generation advances, so an old handle to the slot is stale.
- A *handle* is a slot and a generation. It is the only identity a record has, and a stale
  handle refuses with `compiler-invalidated`.
- A *cell* is a fixed slot in a record that holds one published result: three per source
  version (lex, parse, lower), one per module version (analyze) and one per program version
  (the whole-program check). A cell lives and dies with its record.
- A *root* owns records. Every request owns one root per database it touches, released
  when the last clone of the request is dropped. A live session owns two more: the *active*
  root owns the published program version, and the *spare* root the version an edit
  prepared or the one a commit displaced.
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
stage that was the whole-program check memo, which Salsa still kept: it held one owner
reference to the program record it checked, and through it the module and source records
whose analyses it read. Salsa replaces a check memo when an input it read changes and keeps
the replaced memo until its next revision, so between operations a session's arenas held
the active and spare programs and at most one replaced one. Stage 2 moved that ownership to
the session's roots and removed the memo.

**What it costs.** Every changed bill that a test pins is derived term by term in that
test; the rows marked unpinned are derived from the code.

| Bill | Before | Stage 1 | Derivation |
| --- | --- | --- | --- |
| A phase's publication, admitted at begin | 2 work (retaining the key's source) or 4 (module and source) | 3 work and 64 storage for every phase | the result's shell (one node) and its retirement, the cell's reference, the record's revalidation |
| Reading a source phase's text | free, from the Salsa input | 2 work | the source record's resolution and its text's |
| Lexing and parsing an empty source (`PARSE_DAG`) | 19 work, 960 storage | 25 work, 1,088 storage | 15 work of lexer and parser, plus 5 work and 64 storage per phase |
| Lowering it too (`LOWER_DAG`) | 23 work, 1,088 storage | 32 work, 1,280 storage | 17 work of the three phases, plus 5 work and 64 storage each |
| Analyzing the empty module `empty` (`ANALYZE_EXCLUSIVE`) | 24 work, 214 storage | 23 work, 278 storage | the materialization's 15 work and 214 storage, the publication's 3 work and 64 storage, and the 5 resolutions of the module's texts |
| A warm program check beyond admission | as before | one more unit | the operation records which program record it checks |
| Reading a published cell | none | 2 work | the record's resolution and the retained reference's retirement |
| A phase miss around its exclusive bill (unpinned) | the Salsa memo's wrapper paid the key's seed lookup (9 work) and the ledger lookup (9, or 18 once the role has an entry) twice, and admitted the completed result a second time (23 work for a lex, 24 for a parse or an analysis, 25 for a lowering) | each once, plus 1 work to find the cell empty | the second admission: the role and phase index lookups (9 each), the node's kind and topology checks (2 to 4), the completed entry (1) and the retained result (1 + 1) |
| A cold program check around its work (unpinned) | the producer, 5 work and 208 storage, and the result handle, 1 work and 8 storage | 4 more work and a 40-byte memo shell that nothing admitted | the program's seed (1), its lookup in the memo (1), and the memo's program reference and its release (2); stage 2 replaces all of them |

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
(`every_real_module_input_field_selects_its_own_analysis`), and an input whose text changes
to one an equal input already published reads that input's cell, in a request of its own
while the first request still owns the record, so that only the cell can answer it
(`a_changed_input_reads_the_cell_an_equal_input_published`, which replaced the Salsa memo
test in stage 2). Two inputs with one file and text likewise read one record's three cells,
each read in a request of its own (`identical_inputs_share_one_record_and_its_cells`).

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
  which recomputes nothing (`db::phase::tests`). Since stage 2 each test phase's work starts
  by checking that its publication was admitted, so a miss that charged it after the work
  fails these tests.
- Ownership: a record and its cells go with the last request that owned them, and a later
  miss recomputes; the check memo kept its program, its modules and their eight cells alive
  after the request that checked it (`db::salsa_tests`, rewritten in stage 2).
- The retention gate's bounds followed the new owner, the check memo: at most three programs
  between operations and at most four cells per retained version
  (`crates/wizc/tests/retention.rs`). In the fast gate every owner count and the logical
  capacity stayed constant within each workload: three programs, twelve sources and 48
  cells while edits to the ten-module project were prepared, two programs under budget
  refusal, one across whole-session cycles, and 104 sources and 416 cells while the
  102-module project's files cycled.

**Left for stage 2.** Salsa still owned the source, module and program inputs, their
revisions, the whole-program check memo and the hidden interner for its
`(Program, Option<ModuleFile>)` arguments.

## Stage 2: the program cell and the session's roots

**What changed** (`implemented`). The whole-program check has no Salsa memo either. Each
program record carries one check cell, and a program record is keyed by its module handles,
its entry and its implicit prelude, so it takes the place of Salsa's hidden interner for
`(Program, Option<ModuleFile>)`. `spine::checked` answers a program version from its cell
and otherwise runs a miss:

1. The operation admitted the program's source, module and program records under the
   request's root before it began, and it analyzes every module before it asks the cell;
   the check reads those analyses from the request's ledger.
2. The caller's result handle and the cell's resolution are admitted first, on a hit and a
   miss alike. A miss then admits the producer's three shells and two handles with their
   retirement, and one unit for the record's revalidation, before the work.
3. The checker runs with no store lease held.
4. `ArenaStore::prepare_check` leases the store, revalidates that the program record is
   live and its cell empty, and polls under the lease.
5. The producer's handle moves into the cell, an infallible write into a slot the record
   already has; the caller keeps the handle it prepaid.

A failure, cancellation or panic before step 5 leaves the cell empty. A hit replays no check
bill through the ledger, as the Salsa memo's hit did not; each module's analysis still
replays its own.

`Session` owns its versions through two roots (`spine::Versions`). Opening a session puts
its checked program under the active root. Preparing an edit checks the candidate and then
stages it: a fresh root adopts the candidate's program, and only then does the previous
spare root go, so a refusal, cancellation or panic while staging leaves both versions in
place. Committing swaps the two roots, which cannot fail. Dropping a root releases what only
it kept alive, so between operations a session's arenas hold its active version and at most
one spare, and the two differ in at most one module.

Salsa is out of the query path: no compiler query is a tracked function any more, and
`operation::run` no longer attaches Salsa, registers its cancellation token or catches its
unwinding. A thread-local
flag marks a thread that is inside an operation, which `require_detached` refuses, and a
per-request claim keeps one operation at a time on a request, which the Salsa registration
used to do as a side effect. The stage 1 bridge is gone with it: the check memo, its shell,
the program owner, the operation's program seed and `operation::outcome`. Salsa still owns
the source, module and program inputs and their setters.

A release now leases the store for one record at a time and drops the results that record
held only after returning the lease (`release_with`). In stage 1 a release freed every
record's cells under one lease, and a metered lease that another thread requested meanwhile
refused with `compiler-invalidated`; freeing a displaced version's parse trees, analyses and
check now happens with the store available, and the lease covers only the owner counts,
indexes and free lists it protects.

`ArenaCounts` gains `buckets`, the text and program fingerprint buckets, and
`logical_capacity` now totals every slot the store has reserved: each arena's records and
free list, the source, module and role indexes, the bucket maps and their buckets, and every
root's member set. The buckets and root sets keep running totals, so reading the counts
stays constant-time.

**What it costs.** Every bill below is derived term by term in the test that pins it
(`db::spine::tests`, `db::accounting::tests`, `api::edit::tests`). The check's own work,
from its module sources to the ready result, is unchanged.

| Bill | Before | Stage 2 | Derivation |
| --- | --- | --- | --- |
| A check whose cell is published, after admission and the module analyses (`HIT`) | 1 work and 8 storage at the base, the result handle, since the memo read was free; stage 1 added the program's seed, 1 work | 2 work, 8 storage | the result handle's retirement and slot (1 work, 8 storage) and the program record's resolution (1) |
| What a missing check admits before its work (`MISS_ADMISSION`) | at the base the producer, 5 work and 208 storage, before the work and the result handle, 1 work and 8 storage, after it; stage 1 added 4 work and an unadmitted shell | 8 work, 216 storage, all before the work | a hit's 2 work and 8 storage; the producer's three shells (3 x 64 storage) and two handles (2 x 8) with their five units of retirement; the record's revalidation (1) |
| Publishing a check | Salsa's memo box, which nothing admitted | nothing | the revalidation was admitted before the work, and `prepare_check` only polls |
| A session's first version (`Versions::new`) or a staged edit (`Versions::stage`), when the root arena has a free slot | none | 15 work, 32 storage | the root's slot and record retirement (1 + 1); the program's retain and its release (1 + 1); the adoption: one unit, the member lookup (8 + 1), the member's retirement (1) and the member set's first four slots (4 x 8 storage) |
| A session's structural retirement walk | 52 work, 54 with spare inputs | 55, 58 | the versions' shell (1), the active root (1) and the spare root's option (1, or 2 when it holds one) |
| Releasing a root | nothing | nothing | releases charge nothing |

Over a whole check this is the base's bill plus 2 work when the check runs (the cell's
resolution and the revalidation) and plus 1 when the cell answers (its resolution), against
4 and 1 in stage 1. A session's open pays its first version on top, and so does each edit
that reaches its staging; a root arena without a free slot also pays its growth.

**Query counts.** The check count now rises when a program cell misses.
`crates/wizc/tests/incremental.rs` and `crates/wizc/tests/queries.rs` pass unchanged, 5 and 44
tests, so the deltas they pin hold exactly.

**Tests** (`tested`: the whole library's 1,735 unit tests, and
`crates/wizc/tests/incremental.rs`, `queries.rs`, `resilience.rs` and `retention.rs`, 5, 44,
36 and 6 passed).

- The program cell: the check's work starts by checking the request's bill since the cell
  was asked, so a miss that admitted its cell after the work fails; a hit in a second
  request, while the first still owns the program, is answered by the cell alone; the hit's
  bill and the miss's admission are exact, and one unit short refuses, the miss before its
  work starts; a limit that ends at any unit of the admission, a quarter, half and three
  quarters into the work or at its last unit leaves the cell empty, the store holds nothing
  once the request drops, and the retry publishes; cancellation or a panic while the store
  is leased to find the cell empty, to read it published or to publish into it publishes
  nothing and releases everything with the request (`db::spine::tests`).
- The store: a check cell reads for one unit, publishes once and only into a live record,
  and refuses a stale handle with `compiler-invalidated`; cancellation or a panic at every
  boundary of a read or a publication leaves the cell as it was (`db::accounting::tests`).
- The versions: a stage and a first version charge the derived bill and refuse one unit
  short, keeping both versions; cancellation or a panic at every boundary of a stage keeps
  both (`db::spine::tests`). Through the public `Session::retained` counts, a session holds
  one root and one program when opened and two of each after committed, discarded,
  cancelled, withdrawn and reverted edits; a refusal at an edit's first units or partway
  through leaves one of each, and one at its last unit leaves the staged candidate as the
  spare (`api::edit::tests`).
- Release and destruction: a release returns every lease while the results of the record it
  freed are still alive, and when it is over none is (`db::accounting::tests`); every
  `ArenaCounts` dimension moves with a check and its release, and the next check reuses
  every freed slot; dropping a session leaves no record, cell, bucket or root; dropping a
  database and then a session's versions destroys the store and every output it retained
  (`db::spine::tests`, `api::edit::tests`).
- The retention gate allows the session's two roots and at most two programs, one version of
  every input and the spare's one other, the four phase cells of each and each program's
  check cell, and one bucket per live text or program, and records the buckets in its JSON
  (`crates/wizc/tests/retention.rs`). In the fast gate every owner count and the logical
  capacity stayed constant within each workload: two roots, two programs, 11 sources and 11
  modules, 40 texts, 46 cells and 42 buckets in the four workloads over the ten-module
  project; 103 sources and modules, 414 cells and 410 buckets while the 102-module
  project's files cycled; one root and one program across whole-session cycles. The
  budget-failure workload now sets its limit from the exact bill of each edit, read cold and
  then again once the edit's version is the spare. Such an edit's check is a cell hit, and
  the binary search the workload used before converged on a cold refusal above that bill, so
  one warm edit fit under the limit that is meant to refuse every edit.

**Left for later stages.** Salsa still owns the source, module and program inputs and their
revisions, and `prepare_edit` still builds its candidate through Salsa setters. The
admission of each input still reads its whole text on every call, about 5 units of work a
byte, as the proposal's row records. Stage 3 makes the inputs arena records, gives the
one-shot formatter, merge, REPL and project users scoped roots and removes Salsa; stage 4
extends the retention plateau rule to owner counts and logical capacity and retains a soak.
