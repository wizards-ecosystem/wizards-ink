# Compiler-owned query spine: phase cells, program cell, session roots

- Date: 2026-10-02
- Lifecycle: implementation record
- Status: stages 1 to 4 implemented and tested on `lane/spine` from base `ff3358c`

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
- An *input* (`SourceFile`, `ModuleFile` or `Program`) is a handle to a source, module or
  program record, made by admitting the input to a request. Until stage 3, Salsa owned the
  inputs.
- A *cell* is a fixed slot in a record that holds one published result: three per source
  version (lex, parse, lower), one per module version (analyze) and one per program version
  (the whole-program check). A cell lives and dies with its record.
- A *root* owns records. Every request owns one root per database it touches, released
  when the last clone of the request is dropped, or, inside a use, one root private to the
  use. A live session owns one more, the *active* root, which owns the published program
  version, and once an edit has been prepared a second, the *spare* root, which owns the
  version that edit prepared or the one a commit displaced.
- A *use* is one call of a one-shot user, such as the formatter, merge or a project helper,
  on a database it is given. The requests that bind to the database during the use get roots
  and ledgers private to it, and the use's guard releases them when the use ends, however it
  ends.
- The *ledger* is a request's account of the phase results it has paid for, per analysis
  role. A request pays for a result once per role, whether it computed the result or found
  it published, so its bill does not depend on what the database already held. A ledger
  lives with the root it belongs to: for the request's life outside any use, and for one use
  inside one, so a request that runs several uses of a database one after another pays each
  use's phases.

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

## Stage 3: inputs as records, scoped uses, and Salsa's removal

**What changed** (`implemented`). Salsa is gone: from `Cargo.toml`, `crates/wizc/Cargo.toml`,
`Cargo.lock` and `fuzz/Cargo.lock`, and `db/salsa_tests.rs` with it. The three inputs are
handles to arena records: a `SourceFile` names a source version, a `ModuleFile` a module
version and a `Program` a program version. Each constructor admits its input to the request,
as an operation's admission did in stage 2, and then retains the record under the request's
root, which owns it until the request drops. `SourceFile::new` keeps its signature, which the
formatter calls. `ModuleFile::new` takes the path, text and name it used to read from its
Salsa fields. `ModuleFile::prelude` is the only way to make a module flagged as the prelude,
and it always gives the canonical one. `Program::new` names the implicit prelude itself when
none of its files is the prelude. Records are keyed by their content, so requests that
construct equal inputs hold one record between them, each as one of its owners.

A record never changes, so a changed input is a new record. `prepare_edit` builds its
candidate from new records instead of Salsa setters: the edited module's version, and a
program over it and the other active module inputs, which the request's root owns until the
session's spare root adopts the checked version. The session keeps only its active module
inputs. The spare's inputs are records the spare root owns and are released with it, so the
program input slot and the per-module spare input slots are gone. So is the implicit prelude
cache with its builder lock and waiters: the prelude is a record found by its content, like
any other.

An operation still admits every input before it runs. Admitting a record resolves it, admits
its texts to the request's registries as before, and only then binds the request's root and
adopts the record, so a refusal during admission leaves no root behind. A source record
holds its file key rather than the path it was spelled with, so its admission goes straight
to the registry without normalizing a path again; a module record keeps its spelling and is
admitted by it.

One-shot users run as uses. `RootDatabase::with_database` opens the use, and its guard
(`root::scoped::Use`) holds the use's bindings: a request that binds to the database during
the use gets a root and a ledger private to it, and the guard drops them when the use ends,
by returning, by an error, by cancellation or by a panic, and gives back any use it was
opened inside. The formatter, merge, the REPL's lexing, the project helpers
(`analyze_source_with_request`, `reanalyze_source`, `with_prelude_with_request`,
`check_modules_with_request`) and the standalone check's prelude all take their database
through a use. A session's requests bind outside any use (`RootDatabase::database`), so the
session's versions can adopt the program they checked; their roots go when the request
drops.

The compiler control's stop signals are removed with their tests: at stage 2 their last
user was the prelude cache's waiter wake-up. The tests that watched a stop through a signal
to see that no registry or store mutex was held now watch every charge, poll and stop of a
probe budget instead.

**What it costs.** Each changed bill that a test pins is derived in that test; the rows
marked unpinned are derived from the code.

| Bill | Stage 2 | Stage 3 | Derivation |
| --- | --- | --- | --- |
| Constructing an input | a poll; the Salsa input was free | what stage 2's operation paid when it first used the input: the input's admission and the record's retention under the request's root | pinned exactly, and refused one unit short, by `input_constructors_have_exact_bills_and_leave_nothing_behind_their_requests` |
| An operation's admission of an input | the Salsa fields read free, the texts admitted and the records retained | the record resolved, its texts admitted (registry hits when the request made the input) and the record adopted, a lookup that changes nothing when the request already owns it | a one-module program's record and list cost 2 work and four slots, and each module's record and four texts 5 work; the implicit prelude is priced as admitting it alone prices it (`zero_cardinality_limits_refuse_before_analysis_and_before_any_root`) |
| Admitting a source record (unpinned) | the path normalized, then the registry | the registry only | the record holds the file key (`admit_key`) |
| A session's structural retirement walk | 55, 58 with a spare | 46, 47 | the shell (1), the modules (1 + 3 x 9), the checked tables and the entry (1 + 1), the module inputs and the revisions (1 + 3 each), the project flag (1), the role (3), and the versions (3, or 4 with a spare); the program input slot is gone, and a module input is one handle |
| An edit's publication reserve, the larger of its commit and its drop (unpinned) | a commit: 8, the displaced spare module and spare program inputs (1 or 2 each), the modules and 3; a drop: 2 + 5 and the candidate's modules | a commit: 8, the replaced module input, the modules, the checked tables and the revision; a drop: 2, the index, module input, checked tables and revision, and the candidate's modules | the candidate holds no program input, and the spare's inputs are records whose release charges nothing; the whole reserve still refuses one unit short (`edit_publication_retirement_refuses_one_under_without_publishing`) |
| A request that runs several helpers on one database, each a use of its own (unpinned) | one root and ledger carried the request's records and results from one call to the next | each use's root and ledger go when it ends, so a later helper computes and pays again the phases of a module an earlier one computed | a REPL compile's three project helpers analyze the session's module and the prelude twice: every phase count is 4 where it was 2, and the request's work and storage rise 10 and 19 percent, from 251,243 to 277,006 work and from 2,274,638 to 2,703,697 storage, in a reviewer's probe of `b83a1cf` and `c5b3f12`; the standard inventory and rename's validation run several helpers the same way. Stage 4 lets one enclosing use carry them |

Warm calls that find their result in the request's own ledger cost what they did, and the
work beyond admission of a warm `lex`, `lower_source`, `analyze_in` and program check is still
independent of the source's length (`tested` at 0 and 4,096 bytes).

**Query counts.** `crates/wizc/tests/incremental.rs` and `crates/wizc/tests/queries.rs` pass
unchanged, 5 and 44 tests, so the deltas they pin hold exactly. Inputs with equal content
were one source or module version since stage 1; now they are also one input, so the tests
that compared two such inputs compare one handle, and the test that changed an input's text
to one an equal input had published went with the setters.

**Tests** (`tested`: the whole library's 1,717 unit tests, and
`crates/wizc/tests/incremental.rs`, `queries.rs`, `resilience.rs` and `retention.rs`, 5, 44,
36 and 6 passed).

- Inputs: each constructor's exact bill succeeds and one unit short refuses, either way
  leaving nothing once its request drops, and a stopped request touches nothing; equal inputs
  are one record owned by every request that made them; a program names the implicit prelude
  only when none of its files is the prelude; only `ModuleFile::prelude` makes a prelude,
  and an ordinary module with the prelude's name, path and text has its own analysis over the
  shared lowering (`db::input::tests`). A handle whose record was released refuses with
  `compiler-invalidated`, and an input made again is a new record whose cells are computed
  again (`db::phase::tests`).
- Admission: a cardinality refusal leaves no root and has the derived bill; a target's
  identity keeps the order, multiplicity and entry of its files and whether the prelude is
  among them; the module, target and source registries and the store charge and stop with
  their mutexes unlocked (`db::operation::admission::tests`, `db::operation::source::tests`,
  `db::root::tests`).
- Uses: the formatter, merge, analysis, the prelude and the check, each run as a use of a
  database that ends by success, by a refusal halfway through its work, or by a cancellation
  or a panic as soon as it holds a source record. The use held a root of its own, the
  database holds nothing afterwards, and the next use succeeds. A REPL session through
  `repl::run`, whose database lives as long as an entry, never holds more than one use's root
  at a time across a declaration, an expression, a rejected entry, an entry over three lines
  and `:source`, and its last use leaves its store empty; the REPL exposes no cancellation,
  and a panic in an entry unwinds out of the entry with its database. A use opened inside
  another binds and releases its own roots, also when it unwinds, and gives the outer use its
  roots back (`db::root::tests`).
- Edits: a candidate is the active modules with the edited one replaced, and through 32
  edits, every third one dropped, the arenas hold two roots, two programs, four modules and
  four sources; unchanged, unknown, refused and stopped preparations create no record
  (`api::edit::tests`).
- What `salsa_tests.rs` characterized and still holds moved to the spine's own tests: a
  cancelled request checks nothing; checked and lexed results outlive their records, a
  changed input and the database; edit and revert cycles keep every arena count at its first
  cycle's value (`db::spine::tests`, `db::frontend::tests`). Its tests of Salsa's own
  behavior (inputs created outside every bill, a memo's cancellation and retry, LRU eviction)
  went with Salsa, and so did the prelude cache's builder and waiter tests, the tests of a
  prelude input whose fields a setter changed, and the stop-signal tests.
- The retention gate counts the session's module inputs and trait tables, which stay
  constant, and keeps stage 2's arena bounds; the spare-input and program-input dimensions
  went with the slots they counted, and its JSON carries `moduleInputs` instead
  (`crates/wizc/tests/retention.rs`, `benchmarks/editor-retention/README.md`). In the fast
  gate every owner count and the logical capacity stayed at stage 2's values within each
  workload, and the live bytes of each workload's samples are about 4 percent below stage 2's
  run, for example 1,054,424 against 1,099,290 in alternating edits and 735,788 against
  784,289 in session cycles.

**Left for stage 4.** The retention plateau rule extends to owner counts and logical
capacity, and a soak record is retained, as G-024 requires. The admission of each input still
reads its whole text on every call, as the proposal's row records.

## Stage 4: the retained-state plateau

**What changed** (`implemented`). The retention gate's plateau rule now covers the owner
counts and the arenas' logical capacity as well as live bytes
(`crates/wizc/tests/retention.rs`, `owner_floors_hold`). For each of the twelve owner
dimensions a session reports (its module inputs and trait tables, and the arenas' texts,
sources, modules, programs, roles, roots, cache cells, buckets, free slots and logical
capacity), the smallest value over the second half of the sampled window may not exceed
the smallest over the first. The byte rule compares the same floors with an allowance; the
owner rule has none, since a count is exact and one record more on the floor is growth.
Comparing floors keeps the rule from reading a count that differs between kinds of
operation as growth, and sensitive to one that accumulates.

The structural bounds of stage 2 stay beside the new rule: two roots and two programs, the
active version of every input and the spare's one other, and the cells, names and buckets
they carry. A leak that stops growing before the first sample leaves both floors equal. The
review of stages 1 and 2 met one: its control in which a freed program dropped its module
handles without releasing them leaked module versions that are keyed by content, so each
workload's leak saturated during the warmup, and only the bounds caught it.

A seventh workload, `buffer-open-close`, drives editor buffers through the session the way
the language service handles them. A buffer over a file the program already holds is
committed as an edit when it opens, and closing it reloads the project from disk and
refreshes the session with that (`prepare_refresh`), which replaces the session's graph.
A buffer over a file no program holds gets a session of its own, which closing drops. No
other workload refreshes a session.

A use opened inside another use of the same database now joins it instead of binding roots
of its own (`root::scoped::Use`): the inner use's requests bind the outer use's roots and
ledgers, and only the outer use's guard releases them, on every exit as before. A caller
that runs several helpers on one database can therefore wrap them in one use and keep what
each computed for the next, which stage 3's per-call uses lost (the last row of stage 3's
cost table). The REPL compile (`repl.rs`, `Repl::compile_with`) now runs as one use, so
its checks read the analyses its module sets made instead of computing them again
(`a_compile_computes_each_phase_once_and_leaves_its_database_empty`). The standard
inventory (`inventory.rs`) and rename's validation (`api/rename.rs`) need the same wrap,
one each; those files are outside this record's change, so until they wrap their helpers,
each still computes its module and prelude phases twice.

**Tests** (`tested`: the retention test's 8 tests, in 284 s, and the root module's 18).

- `an_owner_count_that_rises_inside_its_bound_fails_the_floor_rule`: a session that holds one
  version over the first half and two over the second stays inside the bounds and fails the
  floor rule, naming the arena's programs; the same lean state held throughout passes.
- `a_leak_that_stopped_before_the_first_sample_is_caught_by_a_bound`: three programs held
  throughout leave every floor flat and fail the bounds.
- `every_retained_owner_dimension_is_gated`: growth in any of the twelve dimensions at the
  last sample fails and names the owner.
- `project_helpers_inside_one_use_compute_each_phase_once`: the three project helpers a
  REPL compile runs, with one request on one database, compute every phase of the module
  and the prelude twice as uses of their own (each count 4) and once inside one enclosing
  use (each count 2), at a smaller bill in work and storage, and the enclosing use leaves
  nothing. `a_use_inside_another_joins_it_until_the_outer_use_ends`: what an inner use
  admits stays with the outer use's root, also when the inner use unwinds, until the outer
  use ends.
- The fast gate (`retained_editor_state_plateaus`): in every workload each owner count and
  the logical capacity stayed constant, at stage 3's values in the six earlier workloads,
  and the live-bytes floors of the two halves were equal. `buffer-open-close` holds what a
  freshly opened session holds, one root, one program, ten sources and modules, 41 cells,
  40 buckets and a logical capacity of 484, the values `session-cycles` holds.

**The soak** (`tested`, one release run on one machine). `WIZZY_RETENTION_SOAK=1` ran the
seven workloads at their full counts, from 25,000 to 100,000 operations each, from the clean
tree of `82d34b2` in 4,624 s, retained as
[soak-2026-10-03.json](../../benchmarks/editor-retention/soak-2026-10-03.json) and entered
in [RESULTS.md](../../benchmarks/editor-retention/RESULTS.md). In every workload the
live-bytes floors of the two halves are equal to the byte, and every owner count and the
logical capacity holds one value across the window, so none of them has a positive slope
against operation count while the project size is fixed. Other contributors' builds and
tests held the machine's other build slots for most of the run, at a median processor load
of 50 percent, which the wall times carry and the counts and bytes do not; it decides only
which class each request of `cancelled-edits` falls in. The joining rule above came after
this run and changes no path its workloads take: none of them opens a use inside another.
After the run, `buffer-open-close`'s two texts moved out of the test's source into fixture
files (`crates/wizc/tests/fixtures/embedded/programs/retention/`), which must be in
canonical `wzi fmt` form. The file outside the project is the same to the byte; each of the
eight buffers is now the formatter's three-line form of the one-line text the run opened, a
whitespace change the run did not measure.

**What remains.** The admission of each input still reads its whole text on every call. A
request that checks a program admits every module of it by its text, as at the base: the
request's source registry copies a text it has not seen and compares one it has, at about 5
units of work a byte, inside the request's declared source limits, and the copy goes with
the request, so the cost is per operation and never retained. A constant-time repeated
admission belongs to edit latency, which
[G-028](../../ROADMAP.md#m1-foundation-repair-and-the-final-pre-baseline-surface)'s scale
gate measures, rather than to the retention G-024 bounds; it stays open there. The
standard inventory and rename's validation compute their phases twice until they wrap
their helpers in one use. Whether the program cell records the check's bill and
replays it on a hit, as phases do, is the owner's decision; under that rule a warm edit of a
large program would be billed its whole check, so an edit that fits a limit today could
refuse. G-024's other conditions, a frontend profile control on the CLI, the LSP and MCP, a
nightly memory-ceiling job and the fuzzed diagnostic matrix, are outside this record.

## G-028, stage 1: independently owned inference results, 2026-10-07

Function, constant and test inference now starts with its own admitted semantic table and
capacity owner. The existing semantic `Checker` produces a `BodyResult` whose tables are
private and whose assembly consumes it. Assembly reserves the destination capacity before
moving each field, rejects overlapping resolution keys, preserves diagnostic and binding
order, and retires the emptied source tables and their capacity records. Constants still
check in dependency order; their inferred types feed subsequent bodies. Every existing
resolution, type, closure, interface-witness and frame-layout field reaches the assembled
module tables.

This is `implemented` and `tested` ownership separation, not selective reuse. The program
cell remains the database boundary. Linearity, cleanup, effects and determinism still run
over the complete assembled program, with the same diagnostic-soundness gates. The checked
module order, execution identity, backend-facing type representation and execution API are
unchanged. Stable definitions, consumed outlines, summary dependencies, recursive-component
solving, transactional reuse and scale qualification remain G-028 work.

The interface carryover review also found two incomplete retirement paths. A bounded call
formatted temporary obligation text, copied it into the obligation, then dropped the
temporary without orderly retirement. Conformance search, signature comparison and mismatch
reporting released nested owned types after charging only their top-level arity or one
unit. The call now retires the temporary on success or ordinary failure, preserving prepaid
destruction after a sticky stop. The conformance paths walk every owned type and container
before release, including the substituted types retained for mismatch diagnostics.

`independent_inference_results_equal_cumulative_tables` compares every inference table field
against the former cumulative-checker path using existing fixtures for constants, defaults,
closures, tests, conditional conformances and diagnostics. The body-result boundary test
checks exact and one-unit-short work/storage limits and injects failure, cancellation and
panic at every retirement admission and poll, asserting no accounting after a stop. The
nested interface retirement test derives its bill from the authored type's owners; the
entailment boundary test now traverses nested interface arguments through conditional
conformances. These tests qualify this stage's ownership boundaries; they do not establish
definition reuse or a scale bound.

## G-028, stage 2: canonical writeback facts, 2026-10-07

The checker now records `writeback_drops[(call, ordinal)]` for the caller ownership
state at a failed writeback. Ordinals include scalar `inout` parameters and follow
resolved parameter order, as [ADR-0151](../decisions/0151-failed-writeback-cleanup-follows-delivery-ownership.md)
requires. The existing linearity state supplies the facts: argument temporaries have
transferred, all owned writeback destinations are absent, and only preceding successful
refills have restored their destinations. Partial destinations retain other moved paths
and their lexical acquisition identities. Inout parameters retain the values physically
owned by the current frame: untouched and restored parameters participate in caller
cleanup. Only transferred paths and delivery-owned finals and result are excluded. The
scratch state represents a parameter as live while preserving its original source-level
borrow restriction when ordinary analysis resumes. A scalar field under a linear root
still leaves a moved path until refill: `inout` transfers its stored value regardless of `Copy`. Indexed
destinations retain their collection root; dynamic holes are represented by the value,
not by inventing a constant field path. The ordinary analysis state is restored after this
scratch analysis. Expression evaluation order is unchanged.

The field is a fifth staged cleanup-plan map. It participates in complete table assembly,
logical capacity reservation, collision validation, atomic publication and normal and
abnormal retirement. The empty table retirement bill grows from 25 to 26 owners. The
two-module nested-publication fixture adds eight work units: each module admits one map
owner, prepares one capacity reservation and commits one capacity and one map batch.
Its storage bill adds two 64-byte logical map owners. Exact and one-unit-short limits
retain these derived bills rather than weakening their assertions.

The writeback tests cover whole and partial destinations, a previously moved sibling,
reordered arguments, scalar ordinal counting, borrowed parameters and a transferred
temporary. A real checked resource call confirms that the temporary is absent from the
published facts. Whole and partial named forwarding preserve untouched and restored
frame parameters; a builtin receiver call preserves both parameters as well. Scalar
resource-field and nested indexed destinations distinguish moved paths from value holes.
The new field also has a late-module collision control and exhaustive
admission/poll failure, cancellation and panic controls through publication. These are
checker-producer controls. Runtime selection and independent bytecode validation belong
to WIR-M's corrective stage; this checkpoint does not change either backend's plan
selection. Definition-result rebinding and selective inference reuse remain the next
parts of this delivery stage.

## G-028, stage 2: consumed inference reuse, 2026-10-07

Constant, function and test inference now produces immutable results that a session edit
can reuse. Definition keys identify their kind, module, name, containing conformance and
written receiver dispatch. Fingerprints select buckets; metered equality checks every key
component and refuses ambiguous matches. Resolved outlines record signatures, bounds,
interface requirements, conformance witnesses, nominal layouts and cleanup declarations.
Parameter outlines include the syntax-derived nonescaping summary consumed by closure
inference: a body edit that starts retaining a callback invalidates its callers even
when its return type stays the same.
Constant outlines receive their inferred types in dependency order. A constant's own
annotation dependency is distinct from its inferred output, so an unchanged dependent can
reuse inference when a preceding constant's value changes without changing its type.

The existing checker records actual namespace, receiver, written-type, effect and interface
lookups. The recorder remains outside speculative rollback: rejected overloads, missing
names and diagnostic suggestions remain dependencies. Revalidation compares those lookup
results and the transitive resolved outlines they consume, including nominal fields and
conformance candidates. It does not infer dependencies from identifier tokens.

Each retained result owns its inferred tables, resolved constant type where applicable,
source slice, dependencies and a projection of the bindings its facts use. The projection
contains dense-to-stable definition bindings and owner-relative AST coordinates and spans,
including callee-owned default expressions. It retains no previous catalog, AST or world.
Assembly copies and rebinds every table field through the existing admitted producer.
The program cell publishes the assembled checked execution snapshot and inference archive
together after successful checking. A refused edit leaves the active session unchanged.
Spare replacement prepares the immutable payload's orderly retirement outside the store
lease; prepaid construction admissions cover destruction after a stop.

This is `implemented` selective inference reuse, with `tested` controls for an
implementation-only edit, constant value and type changes, missing-name introduction,
exported layout changes, nonescaping-summary changes, broken edits and revert, and shifted
declaration and AST IDs. A cancelled nonescaping-summary edit retains the published
snapshot; the subsequent successful edit agrees with fresh checking and reexecutes only
the changed callee and its caller.
The implementation-only control compares complete final tables and diagnostics with fresh
checking, executes inference once and preserves the other results' actual `Arc` identities.
The public semantic counters count real checker executions and validated reuses, including
work later discarded. Result identity snapshots retain the actual immutable owners, so
client-held snapshots contribute to retention. Sixteen successive independent-body edits
release displaced results beyond the active and spare versions; two explicit clients keep
their original result alive until both release it.

The new optional inference archive adds one admitted owner to each checked-program shell:
its derived fixed retirement bill is six units, from two each for the checked handle,
program record plus optional archive, and program handle. Its three logical nodes and two
handle slots are unchanged. Immutable result retirement walks table, projection and
dependency payloads regardless of sampled reference counts, so concurrent handle release
cannot bypass payload accounting. Exact and one-unit-short limits and injected ordinary
failure, cancellation and panic cover that retirement path.
Spare replacement also admits a temporary result handle and resolves its root, member and
program before preparing payload retirement: four work units and one logical handle slot
above the first-version ownership bill, even when that spare has no published check.

Linearity, cleanup, effects and determinism still run over the complete freshly assembled
program with the existing diagnostic gates. Global summary reuse, recursive-component
propagation, source-admission and inferred-type cost measurements, speculative rename
reuse, and the final widened scale qualification remain required G-028 work. The controls
above do not establish those later acceptance conditions or a latency bound.

Integration with the canonical inout producer copies each call's ordered source modes
through the same admitted result rebinding. A control shifts declaration, expression,
span and nominal type identities while preserving a caller that mixes reordered
`Copy` and `Move` arguments. Its real inference result is reused, both failed-writeback
ordinals survive and all final tables and diagnostics equal a fresh check. The request's
existing reuse entry accepts the previous checked-program snapshot; archive extraction
stays inside the database query, so isolated editor candidates need no archive internals.


## 2026-10-07: consumed per-definition linearity results

Linearity now analyzes each function, its defaults and nested closures, or test block
through the existing walk. Each immutable result owns temporary allocation, body patches,
cleanup and unwind plans, failed-writeback plans and diagnostics. Assembly rebinds those
facts into the current execution snapshot before the existing whole-program publication
boundary. A failed or cancelled candidate cannot publish a partial set of linearity facts.

Reuse requires the same actual inference result owner and valid consumed binding
projection. That owner already validates the declaration signature, nonescaping summary,
actual lookup events and transitive nominal and conformance outlines. Resource status,
close declarations, structural Copy dependencies, field types and closure capture facts
therefore invalidate linearity even when expression type names and return types stay the
same. Linearity reads those resolved facts; it does not depend on a newly solved effect
summary. Effect and determinism analyses still run freshly and remain separate work.

The implementation-only edit control preserves the other linearity results' actual Arc
identities and executes linearity once. A same-return-type struct-to-resource edit changes
cleanup plans, reexecutes the two dependent bodies and retains unrelated owners. Both
controls compare complete tables, diagnostics and effect summaries with fresh checking.
Public linearity execution and reuse counters record real work, and identity snapshots
retain the immutable result owners. Exact and one-unit-short limits plus injected ordinary
failure, cancellation and panic at every admission and poll cover result construction,
projection, rebinding and normal retirement. Archive retirement includes the full new
payload independently of reference counts.

This section records the consumed linearity boundary. Recursive effect-summary components,
determinism reuse, inferred-type sharing and final scale qualification are still required;
these controls establish no latency bound.


The linearity boundary also enforces the existing comparison-borrow law: a non-Copy
left-hand place stays borrowed until the right operand finishes. Overlapping moves,
inout replacement and writes are refused with `resource-borrow-conflict`; disjoint
fields, Copy-bound generic operands and independently owned temporary operands remain
legal. Receiver mutation is identified by canonical inout source facts: reading a callable
field borrows its receiver without requesting an inout replacement. A concrete callable-field
comparison and an actual inout receiver comparison pair acceptance and refusal.
Separately analyzed closure bodies have their own loan stack. Nested and branching
right operands, abnormal right operands and partial writes have source controls. A shifted
source edit reuses the real inference and linearity owners while rebinding the refusal to
the current span, with complete fresh-check equality. Exact, one-unit-short and every
admission and poll controls cover ordinary failure, cancellation and panic at this boundary.

The combined tuple-delivery control is also tested with actual linearity reuse. An edit
shifts declaration, expression and nominal identities while retaining the unchanged
function owners. Only the edited function runs inference and linearity again. The reused
nested assignment retains each destination's pre-delivery cleanup plan and the right-hand
tuple's moved-field paths, including its final structural residue. Complete tables,
diagnostics and effect summaries equal a fresh check of the edited source. This tests the
cached producer facts; the separate WIRM consumer and ownership validator still need their
own integration evidence.

The consumed binding projection now orders observed definitions, expression and pattern
coordinates, and spans before constructing its compact owner bindings. Previously, draining
the observation set in hash order changed the work spent deduplicating owner spans and the
order of outline revalidation, which stops at the first changed dependency. Identical
imported-signature edits could therefore have different exact request bills. The ordering
vector, sort, transfer and retirement use the same request budget. A public Session control
repeats an imported `answer` return-type change from Int to Str in 24 fresh sessions at
the measured exact work and storage limits, paired with 24 one-work-short refusals;
candidate preparation preserves the original published source in both cases.

## 2026-10-07: speculative query counters

Speculative operations sharing the session database preserve the public `QueryCounts`
contract from ADR-0143: candidate work does not add live-session frontend or program
query misses. The active operation carries its existing speculation role through those
counter sites. Actual inference and linearity execution and reuse counters still include
candidate work, including work whose result the caller discards. No counter is reset or
subtracted, and the candidate uses the same database and phase ownership rules.

Controls check real cold and warm speculative programs followed by a distinct ordinary
program. They also check operation restoration after success, ordinary failure,
cancellation and panic. These counter boundaries are `implemented` and `tested`; the
completion and rename integration must separately preserve the unchanged public
speculative-query control.

## 2026-10-07: consumed effect results and recursive components

Effect checking now retains one immutable result per function or test definition:
its complete authority, capture-origin, effect-parameter, cleanup-parameter, behavior-facet
and unknown summaries, callable-slot facts, actual resolved call edges and diagnostics.
Reuse requires the same validated inference and linearity owners, valid consumed binding
coordinates, and equal complete summaries for every recorded callee. Effect identities
are rebound through stable declaration identities alongside function and AST coordinates.
Public result snapshots expose the actual effect-result Arc identity.

The canonical effect checker solves its resolved call graph with an iterative component
walk. Changed recursive components restart their summaries and callable-slot facts at
bottom, so removing an effect can shrink the result. Components execute in callee order;
callers whose complete dependencies remain equal reuse their immutable result. Newly
discovered dynamic or cleanup call edges and removed edges rebuild the component plan
before publication. The reporting walk uses the same semantic checker as fixed-point
inference; clause and ceiling checks still run against the complete assembled result.

`effect_executions` counts distinct bodies whose checker ran, `effect_iterations` counts
every checker walk, `effect_component_solves` counts actual component solves, and
`effect_reuses` counts consumed immutable results. They include work subsequently
discarded. A body-only edit with an unchanged summary executes one effect body and retains
its callers' identities. A two-function cycle loses its authority effect and rechecks its
caller; removing the cycle's return edge then rechecks only the changed body. A separate
control replaces a suspending read with a print under the same authority effect, proving
that behavior facets invalidate callers and that propagation stops when the complete
summary stays equal. Each control compares complete tables, diagnostics and summaries
with fresh checking.

A polymorphic-default control also removes an obsolete recursive edge: a forwarding
function stops invoking its callback, so its consumer stops reading a default callback
that calls the consumer itself. Three bodies execute across two component plans, six
component solves in total, and the final result agrees with fresh checking. Within each
bottom-reset solve, effect and callable-slot facts grow monotonically; conditional default
and cleanup edges arise from positive set membership. Final pruning removes historical
edges after convergence rather than repeatedly rediscovering them from stale summaries.

Component discovery handles a 2,048-function chain iteratively. Exact and one-unit-short
budgets plus every admission and poll cover ordinary failure, cancellation and panic for
component construction, queue ownership and normal retirement. The immutable global
result boundary has the same controls for payload construction, dependency growth,
projection, rebinding and retirement. Repeated independent edits retain at most the active
and spare inference, linearity and effect owners after client identity snapshots release
them. Payload retirement remains metered independently of Arc reference counts.

This section records effect-result consumption and recursive summary solving.
Determinism-result reuse, actual inferred-type sharing and final scale qualification
remain required; these controls establish no latency bound.


## 2026-10-07: consumed deterministic-scope reach facts

Each function now owns an immutable deterministic-scope reach result: whether its body
contains a deterministic scope, and the resolved functions it calls. The existing reach
fixed point consumes those results after stable-definition rebinding. Unchanged inference
owners reuse the actual result Arc; a changed body collects its facts through the same
canonical traversal used by fresh checking. The compact projection retains only consumed
function identities. Public reach execution and reuse counts and result identities expose
this boundary directly.

A recursive pair loses its last deterministic scope while retaining the unchanged member's
real reach-result owner. The recomputed reach fixed point shrinks to the fresh result.
An independent implementation edit executes reach collection once and retains every other
function's result. Both controls compare complete tables, diagnostics and effect summaries
with fresh checking. The global-owner boundary control also exercises reach construction,
projection, rebinding and full payload retirement at exact and one-unit-short work and
storage limits, and ordinary failure, cancellation and panic at every admission and poll.

The fixed fresh-pass bill changes only in reach collection: per-body result and ordered
callee-set construction, insertion and retirement add 110 work and 1,632 storage to the
aliased-channel control. Its reach phase is now 709 work and 8,864 storage; the other six
phase bills remain unchanged. The composed total is 67,992 work, 684,460 storage and one
diagnostic. The fixed exact and one-unit-short controls use those ownership-derived bills.

This is the consumed reach boundary. Contextual determinism scanning and channel-shape
analysis still execute afresh; their retained results and dependencies remain required.
This evidence does not qualify the final G028 scale gate.

The combined consuming-slice producer adds the base `List<T>` temporary to both normal
and abnormal cleanup at the prelude's slice expression. Determinism consumes both plans.
Isolating those two added drops reproduces the entire integration delta: scanning adds
167 work and 1,352 storage, and workspace retirement adds 17 work and 384 storage. The
fixed phase-bill control now asserts those real checked slice facts before comparing the
bill. With retained reach results, the combined total is 68,176 work, 686,196 storage and
one diagnostic; exact and one-unit-short controls retain their original refusal contract.

## 2026-10-07: shared inferred terms

Body inference retains composite types as canonical immutable terms in the unifier.
Each term stores one shallow type whose children are scalar types, generic parameters or
references to other slots. Slots explicitly distinguish immutable terms from mutable
unification variables; binding, marking and transaction trails only modify variable slots.
A fingerprint selects a collision chain, and exact shallow equality determines reuse.
Repeated tuples and containers therefore retain their common children without cloning
their expanded trees. Written signature substitution preserves these references, and
unification traverses the shared terms. Final tables, diagnostic types and existing world
queries receive materialized public `Ty` values at their established boundaries.

The 512-node limit still counts expanded occurrences, including repeated references to
the same term. Sharing does not increase the accepted type size or change once-per-body
recovery. Canonical terms belong to the existing unifier transaction: rollback removes
new terms and restores collision heads, while committed terms remain available until
the body finishes. Slot, bucket, traversal, publication, rollback and normal retirement
work is admitted through the existing compiler budget. Abnormal release uses prepaid
ownership, including failures before publication.

Controls inspect actual term slots and repeated child identities, compare complete final
tables with fresh checking, force fingerprint collisions, and repeat 256 temporary
insertions and rollbacks without retaining additional terms or growing admitted
capacities. Expanded-size, substitution, occurs-check, marking and probe controls preserve
the distinction between shared terms and free variables. Exact and one-unit-short budgets
and every admission and poll exercise ordinary refusal, cancellation and panic while
checking that rollback restores the original owners. These controls establish the internal
sharing mechanism; integrated compiler-scale latency and memory qualification remain
separate requirements.

The new canonical-term head map adds one root retirement obligation. The empty-body
publication control therefore admits 20 work and 672 storage, replacing 19 work with
the same storage. Its exact and one-unit-short boundaries still test success and refusal.
The first member-fit candidate admission likewise includes four root obligations,
replacing three; every existing error, cancellation and panic boundary remains exercised.

## 2026-10-07: diagnostic line-index consumption

Session diagnostic projection borrows each module's retained source-position index after
the existing complete snapshot validation. That validation still checks all source text,
phase identities and module metadata against the admitted snapshot. Standalone program
views build and normally retire their own temporary indices. Neither path changes
diagnostic ordering, scalar coordinates or payloads.

Controls compare complete diagnostic values for Unicode and CRLF sources, including
labels and fix-its, real semantic errors and empty results. A separate accounting control
validates both views equally and proves that the standalone path's additional work and
storage equal precisely the construction and normal retirement of its temporary indices.
Exact and one-unit-short limits, cancellation and mutated snapshots retain their typed
refusals. This establishes index consumption at diagnostic projection; it does not qualify
the integrated compiler-scale latency gate.

## 2026-10-07: consumed contextual determinism diagnostics

Functions and test blocks now retain immutable determinism diagnostic results. The same
canonical scanner produces fresh results and supplies the facts used by reuse. It records
actual named-body traversal, complete effect-summary reads, and both positive and negative
deterministic-scope reach reads. Reuse requires the unchanged inference and linearity
owners, valid consumed bindings, identical owners for every traversed callee body, and
identical rebound effect and reach summaries. A changed numeric callee whose summaries
stay equal therefore preserves its caller's real diagnostic owner; a contextual channel or
callable traversal rechecks when the actual traversed implementation changes.

Diagnostics retain their explicit module and consumed AST and span bindings. Recording
happens at the canonical output event, so each body result owns precisely the diagnostics
that its scan emits, including contextual output. Rebinding derives each current module
from the same consumed span-owner mappings used for its diagnostic coordinates. It refuses
inconsistent mappings. Prior bodies' output remains outside the result, and all outputs are
still published through the existing atomic program gate.

A source control swaps two returned channel paths while preserving the complete function
signature and both parameters' escape properties. Main retains its inference owner but
replaces its diagnostic owner, removing the alias refusal and matching fresh checking.
Another control inserts a declaration before an unchanged refusal: only the new body runs
determinism again, the old bodies retain their real diagnostic owners, and their diagnostics
rebind to the current coordinates. A two-module control preserves the actual imported
module output owner through a source shift, and a recorded batch control reverses module
order while reusing the real diagnostic Arc and publishing its diagnostic under the new
module ID. Both compare complete tables with fresh checking. The repeated-edit retention
control now includes reach
and diagnostic owners alongside inference, linearity and effects.

Construction, dependency validation, rebinding and full payload retirement share the
request budget. The focused global-owner control covers exact and one-unit-short work
and storage, and every admission and poll under ordinary failure, cancellation and panic.
The transferred diagnostic vector has one normal payload-retirement implementation shared
by effect and determinism results. Retained callee owners point to inference results, never
back to global result archives; active, spare and explicit client owners bound retention.

Channel-shape decomposition and the final widened scale gate remain required. These
semantic controls establish no latency bound.

### 2026-10-07: Transitive nominal shape invalidation control

Contextual diagnostic reuse also requires unchanged transitive nominal outlines.
The inference owner captures its own signature and every consumed binding, then
follows nominal references through field types, variant payloads and generic
arguments. Revalidation compares each captured outline before retaining the
inference owner on which contextual diagnostics depend. The public incremental
control changes an imported leaf field from `Int` to `Channel<Int>` beneath a
generic wrapper in another module, with both acyclic and recursive nominal graphs.
The unchanged consumer receives new inference and diagnostic owners, and its full
checked tables, effect summaries and diagnostics equal fresh checking. This
control validates the existing dependency path; reusable channel-shape summaries
and their recursive solver remain a separate pending delivery.

### 2026-10-07: Shared-type consumer integration

The combined checker controls found two additional consumers of inferred-type sharing.
Callable-field selection now inspects the unifier's shallow type before recognizing a
function field, so an interned function type remains callable. The existing generic
callable-field comparison control preserves its original acceptance. Receiver-viability
lifecycle controls include the fourth unifier-root obligation for the canonical-term
head map; the admission counts change only from one three-work obligation to one
four-work obligation, and every existing abnormal-exit injection remains exercised.

### 2026-10-07: Immutable nominal channel formulas and recursive propagation

Channel-shape analysis now retains one actual immutable result per struct or enum.
Each result owns its declared outline and complete channel formula: an unconditional
channel flag and the ordered generic parameter positions that may contribute a
channel. Dependencies retain stable nominal identities and the exact formulas read.
They retain no prior archive or recursive result graph. Revalidation uses full identity
comparisons after fingerprint lookup and compares complete dependency formulas.

The current nominal graph uses the same iterative recursive-component decomposition
as function effects. Changed components start from empty formulas, including every
member of a cycle; propagation wakes only dependents in that component. A client
retains its actual result when its declaration and consumed formulas are unchanged,
even when a dependency was recomputed. Removing a channel seed or recursive edge can
therefore remove obsolete facts. Fresh checking uses the same solver and type walker.

The controlled archive query returns separate `ShapeResult` rows for nominal
declarations, with actual `ShapeResultIdentity` ownership. The four `shape_*` semantic
counters distinguish evaluated nominal definitions, reused owners, fixed-point
evaluations and dirty components. These results are separate from function inference
rows. `Session::shape_results_with_request` reads the published archive through the
existing controlled lookup. The scale harness compares these actual nominal owners
separately from body owners and records each snapshot request outside edit latency.
Public-query controls retain every owner through budget refusal and cancellation,
including cancellation after acquisition but before publication. Adding a channel to
a struct replaces that struct and its enum consumer; their results equal fresh
checking, and unrelated nominal owners remain shared.

Controls cover unchanged body edits, unchanged dependency formulas, recursive growth
and shrinkage, removed edges, generic parameter-bit removal, and shifted struct and
enum IDs. Checked tables and effect summaries equal fresh checking. Archive/query
construction and normal payload retirement retain exact and one-under limits plus
every admission and poll error, cancellation and panic control. Sixteen nominal edits
retain only the active and spare archive owners and explicitly retained query results;
displaced result owners expire after those owners release them.

The fixed fresh-pass fixture now builds and retires the nominal dependency graph,
component stacks and ownership vectors before emitting the same formulas. Only its
channel-shape phase changes: 534 work / 7,480 storage becomes 966 / 14,784, a delta of
432 / 7,304. Its other six phase bills remain identical; the exact total becomes
68,424 / 691,764 with one diagnostic. This is the standalone source bill before the
separately reviewed consuming-slice correction, whose additional 184 / 1,736 must
remain in the integrated total of 68,608 / 693,500. No request ceiling or refusal
assertion is relaxed.
Final scale qualification remains pending.

### 2026-10-07: Running polls without taking the operation lock

Compiler polls now read an atomic stopped flag before consulting the operation's
locked state. Both transitions to a stopped state publish that flag before
returning. The locked state still owns the first error, cumulative usage and the
publication transition; a stopped poll reads its canonical error there. A running
poll takes no lock. A poisoned state still reaches the existing failure path.

This change removes no poll or resource charge and defers no limit or publication
decision. Controls race cancellation, a budget refusal, an ordinary error and
publication, requiring one winner and the same observed error and usage. Separate
controls retain poisoned-state behavior before and after a stop. These boundaries
are `implemented` and `tested`; performance qualification remains separate.

### 2026-10-07: Request-local dependency evaluation

Inference capture and reuse now share the current lookup snapshots within one checker
request. The Catalog indexes complete stable lookup keys by metered fingerprints and
checks full keys in each collision bucket. Fresh dependency records retain immutable
outline handles from that evaluator; reuse compares their complete retained outlines
with the current snapshot. A hit shares a handle and does not copy an outline.

Complete transitive declaration comparisons are evaluated once per retained prior
Version owner in the current Catalog. Each proof retains that prior owner, so an
address cannot be reused while its proof exists. The first comparison resolves the
full stable declaration identity and compares its complete outline; fingerprints and
addresses never establish semantic equality. Every dependent body still performs a
charged lookup and cancellation poll. Constant-type publication clears and retires
all request-local evaluations before installing the new constant Version. Declaration
namespaces, signatures and visibility are fixed during this interval; the separate
trait memo does not supply lookup snapshot facts.

The evaluator owns its keys, snapshots, collision buckets and proof handles. Budget
callbacks run after its ownership leaves the Catalog's interior borrow. Normal
retirement walks the complete payload, and abnormal release is admitted before
construction. Controls cover colliding full keys, actual snapshot identity sharing,
prior-version proof reuse and refusal, constant-epoch replacement, exact work/storage
limits, and every admission and poll error, cancellation and panic boundary. Fresh
batch equality and the existing semantic invalidation controls remain required. The
retained cold/first-edit probes identify the work this change targets; they do not
qualify this optimization or waive the final scale thresholds.


### 2026-10-07: direct inference assembly

Inference copies immutable body facts directly into the candidate module's tables.
The existing rebinder still translates every recorded field, including canonical
inout source types, and rejects collisions between translated map keys. Fresh bodies
are frozen before their facts are copied; reused bodies retain their actual stored
result handles after source, dependency, and coordinate validation. The intermediate
per-body table and its second insertion and retirement pass are removed from this
production path. Batch checking without an inference archive keeps its owned-body
assembly path.

Vector fields append through the same element copiers with checked final lengths.
The float-expression set reserves for both existing and incoming entries and keeps
set union semantics. All copies target an unpublished compiler transaction: a stopped
copy can leave a partial candidate, which its existing owner retires, but cannot change
a published result. Normal retirement walks the candidate tables and storage owners;
abnormal destruction remains admitted before ownership transfers.

The nonempty-target control covers map collisions, duplicate set entries, diagnostic,
binding, and hole appends, exact work and storage limits, and error, cancellation, and
panic at every admission and poll. Existing complete-field rebinding and incremental
fresh-batch comparisons remain part of qualification. This change removes duplicate
assembly work; it does not establish the final scale thresholds or avoid translating
unchanged modules.

### 2026-10-07: declaration identities during rename

Semantic rename now builds one temporary index from the checker's registered structs,
enums and constants. Each lookup uses the declaration kind, module and complete name
span. This replaces a separate scan of the whole declaration list for every source
declaration. The index preserves the first registered match, including recovered
missing names; rejected duplicate declarations remain absent. Source traversal still
produces the occurrences, and the existing complete-project and virtual-program
validation still decides whether a rename is safe.

The index's construction, growth, rehashing and normal retirement are metered. Its
partial owners have retirement admitted before insertion. Controls compare actual
source identities across two modules with duplicates and missing names, distinguish
every key component, and establish that unrelated declarations do not increase a
lookup's work. Exact and one-under work and storage limits, plus errors, cancellation
and panic at every construction, query and retirement boundary, pass.

The preceding million-line development run at `2a20010a` exhausted the work budget
while collecting rename occurrences, before admitting the virtual program. Its
44.30-second refusal motivated this change; it was measured on a contended host.
The final scale thresholds remain unqualified.

### 2026-10-07: immutable World retirement prerequisite

World retirement now accepts a shared World reference and still walks every retained
payload. Its trait memo copies existing table handles into temporary storage bounded by
the six traits times the settled opaque-module domains. The vector, its maximum entries,
and the copy work are admitted before taking the memo lock. The lock covers only copying
keys and shared handles into reserved slots; the existing table payload retirement walk
and temporary-handle retirement run after unlocking. A poisoned memo still fails clearly.
No reference-count observation omits payload work.

The empty unsettled cache lifecycle changes from 12 work and 192 storage units to 14
and 256 for the temporary vector owner. A settled empty cache with six possible keys
changes from 12 and 240 to 62 and 736: the added vector, six prepaid entry owners,
reserved slots, and bounded copy account for the difference. Populated-memo controls
exercise exact and one-under limits, every admission and poll with ordinary failure,
cancellation, and panic, and preservation of the actual published table handle. Separate
controls check that budget callbacks run outside the lock and retain poison failure.
This prerequisite does not yet share a World between compiler versions or qualify scale.

The existing builtin World has one opaque-module domain, giving twelve possible memo
keys. Its shared retirement adds 98 work and 928 storage units: two vector-shell work
units, twelve entries prepaid at seven units each, twelve copy units, and storage for
one vector owner, twelve entry owners, and twelve slots. The temporary Checked and first
module-registration controls retain this owner-derived increment. Refreshing an empty
unsettled cache instead adds only the vector shell (two work and 64 storage units) and
one retirement admission; its every-admission abnormal control includes that new owner.

### 2026-10-07: candidate roots end with candidate validation

Semantic rename opens an existing bounded database use around candidate input
creation, checking, comparison and retirement. The use owns its temporary program,
role and phase roots, and releases them when validation returns or unwinds. The
original session still owns its unchanged module inputs and semantic results;
candidate checking uses those actual inputs and the existing inference archive.

Previously, a caller's still-live Request retained a completed candidate's roots.
A repeated rename could then hit its published check cell and receive the ordinary
cache-hit bill, while the first rename paid to check it. The existing bounded-use
mechanism fixes that lifetime mismatch without changing published check-cell
accounting or clearing the database. Candidate identity controls now require release
before the caller drops its Request, including cancellation and panic at the answer.
Exact and one-under work and storage controls cover both a fresh session and the same
session after a completed warmup. Each baseline and boundary check starts from the same
capacity state, while the earlier Requests remain live. They compare complete rename
answers, retain sticky refusal and publication checks, and verify the original source
on every session involved.

The original controls compared first-use allocation with released-slot reuse. In their
two-module candidate, source and module backing storage grows from four slots to eight
on first use. Each owner pays four record-relocation work units, four index-growth work
units and 96 storage units for record, free-list and index capacity. Reusing that capacity
correctly costs 16 work and 192 storage units less in total. ADR-0143's actual-allocation
law requires that difference; candidate root release does not discard reusable backing
capacity or invent a second cold charge. The cold and warm controls preserve both
boundaries without changing compiler limits or published check-cell accounting.

### 2026-10-07: current-coordinate copies use checked identity bounds

Freezing a freshly inferred result copies its facts within the same checked module
coordinates. The identity rebinder now retains each module's expression count, pattern
count and source span instead of constructing an identity map entry for every AST node.
Expression and pattern IDs still undergo bounds checks, spans must fit the source, and
module lookup remains explicit. Semantic declaration maps and callee-default module
bindings remain unchanged. The canonical field copiers still record every consumed
coordinate in the compact result projection; retained results continue to validate and
translate that projection against the next compilation.

This removes actual temporary map entries, reservations and their retirement, rather
than replaying or normalizing their old bill. Complete table comparisons cover both the
explicit identity maps and the checked-bound path across defaults, captures, interfaces,
resources and diagnostics. Exact and one-under work and storage controls and every
admission and poll with failure, cancellation and panic cover construction and retirement;
invalid expression, pattern, span and module coordinates still refuse. This change does
not yet share a World or establish a scale threshold.

### 2026-10-07: share a proved unchanged declaration World

The recording checker can retain the actual previous immutable World owner. It requires
an empty prior diagnostic set, unchanged module order, names, paths, entry and prelude,
and the actual analyzed owners for unchanged modules. A changed module must keep every
expression, pattern and type coordinate, function body and item identity, and every byte
outside function bodies. Its naming check runs again, and the canonical escape analysis
must reproduce every parameter's nonescaping bit. Any failed proof uses the complete
existing registration, signature, conformance, resource and inhabitedness path. An
unchanged prelude is proved by its live analyzed owner, not an AST address or fingerprint.

The World becomes an Arc after mutable signature construction; the public World reference
and execution-facing types stay unchanged. Its entire immutable payload and memo snapshot
still undergo normal retirement for every checked owner, regardless of reference counts.
The new Arc owner admits two nodes and one slot (136 storage units), prepays two retirement
work units, and charges one construction work unit. Normal retirement adds exactly two
work units for that owner; the existing temporary-output exact fixture therefore changes
from 1818 to 1820 work with the same 1088 retirement storage. No nested payload work is
removed. Body archives, dependency validation, rebinding and global assembly remain
canonical and execute after this declaration proof.

Controls compare complete fresh tables and effects, prove actual Arc identity for a
same-coordinate body edit, and refuse signature and coordinate changes. A parameter
escape-property change at identical coordinates also refuses. Exact and one-under work
and storage, and every proof admission and poll with failure, cancellation and panic,
cover the proof and shared-owner retirement while the previous checked result survives.
This is a conservative declaration reuse boundary; unchanged module tables still undergo
assembly, and no scale threshold is claimed before measurement.

### 2026-10-07: request leases borrow their existing owners

A request lease now borrows its live compiler control and state mutex instead of cloning
two Arcs on every acquisition and dropping those handles on return. The lease still takes
the ready value out under the state lock, performs compiler work after unlocking, and
returns or poisons the value through the same state transitions. Its Rust lifetime keeps
the Request or Bound owner alive for the entire lease. Concurrent callers retain their
owned Request or Bound across the thread boundary and borrow the lease inside that scope.

No charge, poll, ledger validation, publication gate or lock operation is removed or
batched. Existing operation and frontend controls cover exact budgets, ordinary refusal,
cancellation, contention, reentrancy, poisoning and panic with unlocked value disposal.
This removes actual reference-count operations from a measured frontend hot path; it does
not establish a scale speedup before a source-bound measurement.


### 2026-10-07: boxed request ledger

The request binding now owns its existing ledger through one Box. Ledger leases move
that pointer while retaining the same Ready, Leased and Poisoned transitions, unlocked
budget callbacks and disposal. Phase charges, validation and cancellation polls are
unchanged. Each new database binding admits one logical node (64 storage units), one
construction work unit and one prepaid retirement work unit before allocating the Box;
repeated binding retains the existing owner. The existing Arc owner admission remains
separate. Exact and one-under binding controls cover work and storage, sticky refusal
and immediate root release; existing lease controls cover cancellation, panic,
reentrancy and concurrency. Performance benefit awaits a source-bound measurement.


### 2026-10-07: concrete ledger precharge dispatch

The ledger precharge function now accepts a Sized generic Budget. Both existing
callers supply CompilerControl; the same function body still polls, validates the
account brand and index, checks its begun/completed state, computes checked usage,
charges the request and then publishes the entry usage. Actual boxed-ledger release
assembly showed indirect poll and charge calls through the former trait object.
This signature change permits concrete dispatch without adding a second charge path
or changing accounting, locking or cancellation. Release assembly and a coordinated
source-bound sample determine its effect; no speed guarantee follows from dispatch
removal alone.


### 2026-10-08: usage addition and precharge inlining

Two inline hints expose the existing usage addition and ledger precharge bodies to
the optimizer. No body, charge, validation, poll or lock boundary changed. Release
assembly for `c690d559` has no separate precharge call from PhaseMeter; total-request
charging no longer calls checked_add, while phase charging retains one such call.
The existing 102 compiler-control and ledger tests and the source commit tier pass.

One coordinated regular 100K development sample on clean `c690d559` recorded cold
open 5.2026143s and first edit 0.9554969s. Cold open still exceeds the unchanged 5s
Tier A limit; first edit meets 1s. The five body phases each execute one result and
reuse 16,806 actual immutable owners; all 5,607 nominal shape owners remain identical.
Hover, completion, rename, no-op and cancellation meet their latency limits in this
sample. Peak resident memory is 662,282,240 bytes. Source and binary hashes match
before and after measurement. Other agents paused compiler work during the sample.
This single regular workload does not establish a speedup or qualify the final
integrated shape, repeat, client and resident-memory matrix. The raw sample remains
external immutable evidence named `inline-20261008-tier-a-100k.json`.


A follow-up `#[inline(always)]` hint for checked_add on clean `1468cfb9` removes
its remaining phase-charge call in release assembly; no accounting body changed.
One separately retained coordinated regular 100K sample recorded cold 5.4866223s
and first edit 0.9836606s, with peak resident memory 662,573,056 bytes. Cold still
fails 5s and edit passes 1s. This sample shows no observed latency benefit over the
normal hint, despite confirmed call removal; single samples do not establish a
causal regression either. Reuse identities, other required latencies, source and
binary guards remain intact. The raw external evidence is
`inline-always-20261008-tier-a-100k.json`; broader inlining is not justified by
these measurements alone.

The stronger hint was reverted to the reviewed normal inline hint because the
measurement did not establish a benefit. Both attempted-source evidence and the
earlier normal-hint measurement remain retained; no latency limit changed.

### 2026-10-08: canonical frontend phase usage

The ledger entry now owns the only frontend phase usage record. Each charge keeps
its existing account validation, checked addition and request charge, then updates
that entry. `PhaseMeter` no longer copies the full record into a mirror after every
charge. Finish reads the validated live account once before creating `CompletedPhase`;
the temporary ledger lease ends before result construction or store publication.
Charges made by `prepare_cell` remain outside the recorded exclusive usage.
The existing database lifetime marker preserves `PhaseMeter`'s auto traits.

The new account snapshot prepays one distinct validation work unit at phase begin.
Publication therefore admits four work units instead of three, with unchanged storage;
the getter polls and validates without charging that unit again. Source phase overhead
is derived from those four units and the existing two text resolutions. Exact and
one-under assertions retain their original refusal and rollback requirements. Live
cumulative usage, invalid account lifecycle, sticky refusal, cancellation, panic and
foreign-account publication controls exercise the canonical record directly. Earlier
three-unit bills and failed latency samples above remain historical evidence.

Production release assembly on clean `1945f7b9` retains only the canonical ledger
usage store on successful charge; the full-usage return and mirror stores are gone.
One coordinated regular 100K sample recorded cold 5.2914628s, first edit 0.9717887s,
no-op 1.1852ms, hover 0.7919ms, completion 1.2787294s, rename 3.0034991s and
cancellation response 0.1705ms, with peak resident memory 662,441,984 bytes. Cold
still fails 5s; the other required latency bounds pass. Five body phases each
execute one owner and reuse 16,806 actual owners; all 5,607 shape owners remain.
Cold and edit each add exactly 328 logical work units: 82 admitted module DAGs
times four phase accounts times the new snapshot unit, including replayed phases.
Storage and all other usage dimensions match the retained normal-hint sample.
Source and binary stayed unchanged, and agents paused builds during measurement.
The raw evidence is `canonical-phase-usage-20261009-tier-a-100k.json`. This single
sample establishes neither a speedup nor final integrated matrix qualification.


### 2026-10-08: syntax spans accumulated at attachment

Tree construction now carries each already-resolved token or child-node span into
its existing attachment. The frame retains the first raw child start and the
significant extent; closing it reads those scalars instead of rescanning children.
Trivia and EOF do not extend the extent, empty nodes are excluded, and empty
significant tokens retain their previous behavior. The original MAX sentinel and
first-child fallback remain unchanged. An independent old scan is retained only
as a test oracle for recovered, wrapped and synthetic boundary trees.

One accumulator-update work unit replaces the removed two units per child for
scan and indexed resolution. Existing attachment admissions remain; the empty
fallback still costs one unit. The EOF-only empty parse therefore changes from
13 to 12 work, the empty parse DAG's underlying term from 15 to 14, and the lower
DAG's term from 17 to 16. Storage stays unchanged: scalar state belongs to the
existing frame, with no new owner or collection. Exact and one-under controls
preserve typed refusal and unchanged storage requirements. Refusal and
cancellation before attachment preserve the frame's children and scalar state.
The clean `7884d6d9` production release has no span-rescan loop; bounded assembly
shows the existing attachment calls feeding scalar min/max updates. One coordinated
regular 100K sample recorded cold 5.1324713s, first edit 0.9207431s, no-op 1.213ms,
hover 0.7728ms, completion 1.3150835s, rename 2.9286559s and cancellation response
0.1458ms, with peak resident memory 672,292,864 bytes. Cold still fails 5s; the
other required latency bounds pass. Cold and edit each used 1,235,570 fewer work
units than the canonical-phase-usage sample; storage and all other usage dimensions
were unchanged. Five body phases each executed one owner and reused 16,806 actual
owners; all 5,607 shape owners remained. Source and binary stayed unchanged, and
agents held builds during the sample. The raw evidence is
`parser-span-fold-20261009-tier-a-100k.json`. This single development sample does
not establish a causal speedup or qualify the full integrated matrix.


### 2026-10-08: lowering consumes its existing result-stack tail

Lowering now temporarily owns its existing completed-result vector locally and
passes its tail as a concrete `Drain<Built>` to finish. The drain ends before the
vector returns to the lowerer, before errors propagate, and before the returned
result is pushed. Finish and its transitive helpers do not access either worklist
or its capacity state. A panic discards the unpublished lowerer; it never resumes
with detached capacity. Type lowering keeps its separate `TypeId` split mechanism.

The removed temporary vector reserved `logical_capacity_growth(0, count) * 8`
logical storage bytes per finish. Its growth copied zero existing elements, so
removing it changes no work bill. The actual child-transfer work and explicit
poll remain, as do final typed-vector admissions. No new owner or collection is
introduced: the already admitted vector and its elements move between local and
lowerer ownership. A test-only old split path compares complete arenas, diagnostics,
IDs and closure/recovery metadata, with exact removed storage. Admitted fixtures
exercise empty, small and large tails, prefix and capacity restoration, invalid
starts, error, cancellation and panic while the drain is active. Release evidence
and a coordinated sample remain pending; no speedup is claimed.


### 2026-10-09: lowering tail accounting and development measurement

The public lowering comparison on all 82 modules of the retained regular 100K
input set preserves complete ASTs, diagnostics, closure identities and recovery
metadata. Consuming the existing result-stack tail removes 5,751,112 logical
storage bytes; work and every other usage dimension are unchanged. The comparison
uses separately identified old and new libraries and retains their raw outputs.

The sole development sample on clean `5e9d1e4c` records cold open 5.9698143s and
first edit 0.9983641s. Cold still misses the unchanged 5s Tier A limit; edit meets
1s, and the other latency bounds pass. Peak resident memory is 662,048,768 bytes.
All five body phases execute one result and reuse 16,806 owners; all 5,607 shape
owners remain identical. Source and binary hashes match before and after. No
competing build was observed at admission, but a separate build appeared during
the sample and host load increased. This is a contended observation, not evidence
of a causal speedup or regression. Raw evidence is retained externally as
`lower-owned-drain-20261009-tier-a-100k.json`; final integrated qualification
remains required.

### 2026-10-09: LSP budget controls distinguish allocation history

The fitting and projected-completion boundary controls previously compared a
first query with a second query on the same Service. Fitting an unwritten hole
creates and retires a bounded speculative candidate. Its source and module
slots reuse backing capacity after the first query, following the same actual
allocation rule as semantic rename above. On `22f4fd77`, the second query uses
16 fewer work units and 192 fewer storage units; other usage dimensions match.

Cold controls now use equivalent fresh Services for the measured, exact-budget
and one-under-budget calls. Warm controls use one Service after a completed
warmup, with earlier Requests still alive. Complete answers, exact usage, sticky
refusal, cancellation and temporary-owner publication outcomes remain checked.
No compiler charge, limit or retirement rule changes. The cold and warm fitting
controls and projected hover, definition and completion controls pass. This is
`tested` boundary evidence; the compiler scale matrix remains a separate gate.

### 2026-10-09: dependency discovery selects only consumed children

Expression and statement dependency discovery now collects expression children
inside the existing match arms that consume them. Literal and name expressions,
directly selected map and closure components, blocks, and directly selected
binding or loop components no longer build a discarded child vector. Consuming
arms retain their original first, second, or complete-child selection, including
extra recovered children. The existing match remains the only production kind
dispatch; no cache or selector mode is introduced.

An independent public lowering comparison against owned-Drain pin `5e9d1e4c`
uses the same 82 retained cold-workload inputs. Complete arenas, diagnostics,
cut-short metadata and closure-site identities agree. Counts of actual syntax
child visits, node-kind lookups and selected children independently predict the
removed vector growth work and logical storage. Every module's predicted delta
matches its unnormalized public usage: 516,483 fewer work units and 179,584 fewer
storage bytes in total, with every other usage dimension unchanged. This is
output and accounting evidence, not a latency measurement.

Focused controls preserve ordered dependency roles, nodes and spans for normal,
missing and recovered children; method receivers and named arguments retain their
positions. Exact and one-under budgets, remaining admission sweeps, cancellation
with an existing completed prefix, and cold/warm replay cover the changed boundary.
The empty-source bills and the existing Drain error, cancellation and panic
controls remain unchanged. Prior failed samples stay historical; the final
integrated shape, repeat, client and resident-memory matrix remains required.

### 2026-10-09: repeated definition identity comparisons

Definition identity comparison now accepts the same immutable allocation after
the existing first work charge. Distinct allocations still compare the kind,
fingerprint and all four text fields, including when fingerprints collide. The
same-owner path removes four field checks and two work units per text byte; it
creates no owner and changes no storage bill.

On source `417597f6`, a retained counter run of the regular 100K workload found
392,791 same-owner comparisons during cold checking. Those comparisons traversed
5,403,875 text bytes and charged 12,378,914 additional work units. The counter
instrumentation was removed exactly after the run. These counts identify removed
work; they do not establish a latency improvement. The original integrated
sample still fails the cold and edit bounds, and final scale qualification remains
required. The raw diagnostic receipt is retained externally as
`current417-count-run-20261009/receipt.json`.

Exact one-unit success, zero-budget sticky refusal, distinct-allocation equality
with multibyte text, forced fingerprint collisions, and error, cancellation and
panic at every comparison charge are `tested`. The 28 definition-module tests and
the writing checks pass with this correction.

The same counter run found 50,805 catalog lookups from 16,883 distinct retained
identity allocations, and 252,587 coordinate-owner lookups from 16,806 allocations
during the first edit. Projection rebinding now remembers each allocation's
mapping within the current request. The first lookup retains full collision and
ambiguity checks; later lookups reuse only the definition slot or coordinate-owner
pair. Dependency validation and expression, pattern and span checks still run.
Catalog entries retain a slot, so a constant's replacement version is read from
the current catalog. Each mapping retains its identity owner to prevent address
reuse. Growth, retained handles, entries and retirement are admitted before
ownership; no mutable borrow spans a budget callback. A local guard restores the
detached map on ordinary failure, cancellation or panic.

Mapping controls cover distinct allocations, missing identities, collisions,
constant replacement, reentrancy, growth and exact budgets. The global rebinding
boundary control now constructs equivalent request owners for each cold replay;
each warm replay first completes the same operation with a separate setup meter.
Both histories keep their exact and one-under limits and every admission and poll
failure, cancellation and panic assertion. These controls and all 25 incremental
integration tests pass, including fresh-batch comparisons after edits. This is
`tested` correctness evidence; the integrated latency and memory gates remain open.

### 2026-10-09: scalar work and storage admission

The clean `b07e372c` development run still fails the cold bound: regular 100K
cold checking takes 5.298316s against 5s. The first edit takes 0.924007s, but the
eight repeated edits range from 1.0475337s to 1.1400671s, with median 1.0560882s.
Peak resident memory is 669,380,608 bytes. All five body phases retain 16,806 of
16,807 owners and all 5,607 shape owners remain. Source and production binary
stay unchanged. Host load differs from the earlier sample, so this observation
does not establish a causal latency change. The development output is retained
externally as `corrected-identity-mapping-development-100k-20261009.json`, SHA-256
`a95ea7c42ee53348bdac0529ab4e12bb05e02d377e764295d683d742201cdc50`.

Work and storage charges now check addition and the limit for their changed
dimension. Every other usage field was already admitted and remains unchanged.
General usage updates still check all eight dimensions. Both paths share the
existing operation state transition, including sticky refusal, publication
refusal and poisoned-state behavior. A zero charge still enters that transition.
Phase accounting uses the same scalar updates through its existing detached
ledger lease: poll, validate the account and lifecycle, calculate the update,
admit it, then commit the ledger entry. No callback gains a shared-state borrow.
This removes redundant arithmetic; it changes no logical work or storage bill,
owner, capacity, cancellation boundary or publication rule.

Differential controls compare scalar and general admission with other dimensions
already populated, exact and one-under limits, independent work and storage
overflow, zero charges, cancellation, allocation failure and publication. Ledger
controls cover invalid brands and indices, unstarted and completed accounts,
overflow, ordinary refusal, cancellation and callback panic; failed admission
leaves the entry unchanged. Poisoned-state controls exercise both scalar methods.
The 122 compiler-control, accounting and phase tests, 25 incremental tests and
44 query tests pass, together with format and compiler checks. This is `tested`
correctness evidence. The scalar correction's production measurement and the
complete integrated scale matrix remain required.

### 2026-10-09: final integrated scale evidence

The production compiler at clean `bfb8a059` meets every original Tier A bound in
the [final integrated matrix](../../benchmarks/scale/RESULTS.md#2026-10-09-final-integrated-compiler-matrix).
That record owns the timings, repeated-edit observations, client measurements and
process resident-memory results. Tier B still misses its edit, completion and
rename bounds; no roadmap row is declared held by this measurement.

All ten workloads complete the original eight repetitions and four-client runs.
The observations retain implementation, exported-type, changed-summary, recursive,
import-graph, refused-candidate and repeated/client cases, with actual execution
counts and immutable-owner comparisons. The incremental and query tests at this
revision retain complete fresh-check comparisons and unchanged-publication controls.
Those `tested` semantic controls remain separate from measured latency.

The scalar admission correction preserves the preceding production build's complete
cold and edit usage vectors and retained-owner counts on the same generated inputs.
The matrix uses the unchanged public profiles and thresholds. Source bytes and the
production binary stay unchanged across the run, and independent review checks all
workload results and exact client/repeat pairs. Earlier failed, instrumented and
contended samples remain evidence for their original revisions. Runtime ownership
migration costs and the final integration merge gate are separate qualifications.

### 2026-10-09: retained coordinate and identity assembly inputs

A diagnostic probe of original base `508da58c52bd3c23d576a6aa3b943422d55e0598`
separates assembly work before changing its representation. On regular 100K
input, the first edit takes 0.8610905s. Coordinate and catalog preparation takes
114.6283ms; inference reuse, dependency checks and table rebinding take 367.3919ms;
linearity takes 62.5665ms, effects 130.7416ms, determinism 85.397ms and temporary
retirement 54.7697ms. Two module-copy paths take 0.2049ms and 0.4455ms. These
are instrumented, contended diagnostic observations, not gate evidence. The
ignored `build/compiler-spine-reports/assembly-probe-base` receipt retains source
hashes, the temporary probe, raw output and exact restoration of production
sources. Published thresholds and earlier revision qualifications do not change.

The checker now retains immutable coordinate owners and identity bindings in the
inference archive. Reuse requires the existing declaration-world proof: unchanged
module identity or a body-only edit with unchanged declaration text, node counts,
node spans and declaration coordinates. The retained inputs also name that exact
world through a weak handle. A changed signature, import, source coordinate or
world uses fresh construction. Source validation, body dependency validation,
per-body projection and all five semantic analyses still run. This is
`implemented`; latency qualification remains required.

Coordinate lookup mappings remain private to each request. Retained coordinate
data contains no mutable lookup cache, and bindings are immutable. Every new
record and retained handle admits its storage and abnormal retirement before
ownership. Normal retirement still measures the complete reachable payload.
This changes ownership and construction work, not source acceptance or the
public lifetime of checked results.

The narrower instrumented diagnostic at committed stage `a4a04629` records
181.7248ms for inference source and dependency validation, 118.4301ms for
projection construction across the five body phases, 110.9714ms for inference
table copying and 58.7173ms for catalog construction on its first regular 100K
edit. Coordinate construction is absent on that edit. First edit latency is
0.8869708s, completion 1.3478559s and rename 3.0971342s. The stage-1 probe receipt
retains the raw captures and exact restoration under
`build/compiler-spine-reports/assembly-probe-stage-1`. Instrumentation and host
contention prevent these observations from qualifying published thresholds.

Conformance identity uses the registered header span, from its target through
its interface type, rather than the complete block. A same-width implementation
edit inside that block keeps coordinate and identity inputs valid. Private
assembly controls compare actual retained handles, every owner identity and node
coordinate, and all binding maps with fresh construction. The public incremental
control compares complete tables, diagnostics, summaries, phase counts and
unrelated body identities. New owner controls pin exact and one-under work and
storage and inject failure, cancellation and panic at every admission and poll.

### 2026-10-09: namespace proofs name their actual immutable World

The diagnostic above attributes 181.7248ms of the first 100K edit to source and
dependency validation. A catalog now records the immutable World allocation
from which it was constructed. Captured dependencies retain a weak anchor only
when that catalog names the actual World used for their capture. Validation
reuses the namespace facts when both catalog and capture name the same live
allocation; a changed World, absent binding or mismatched capture takes the
complete lookup reconstruction path. Weak handles retain allocation identity
without retaining the World payload, so a dead allocation cannot become an
address-equality proof for a later World.

The complete catalog-version loop remains after this proof. Inferred constant
types can change through `Catalog::update_constant` while the World remains
identical, and their recorded versions still invalidate consumers. Ordinary
source initializer edits rebuild the World; the public incremental control now
pins that actual identity separately from direct constant-version mutation and
compares complete tables and summaries with fresh checking. Body source bytes
still compare in full before reuse.

The catalog and each dependency record admit their optional weak owner before
construction. An unbound option admits one record and one retirement work unit;
a bound option also admits its logical handle slot and weak retirement unit.
Normal retirement walks both fields when present. The focused bound/unbound
construction, sharing, three proof queries and retirement control pins 23 work
and 272 storage, exact and one-under work/storage, and ordinary failure,
cancellation and panic at every admission and poll. Additional controls pin
constant-version invalidation, new-World negative lookups, mismatched capture,
unbound fallback and a dead old anchor. All 26 public incremental controls pass.

This removes repeated namespace reconstruction under an established immutable
identity proof. It does not cache whole-program checking, change source
admission or retire less payload. A fresh cost breakdown and the coordinated
quiet Tier A/B matrix remain separate evidence.

## 2026-10-09 request-scoped projection bindings

A retained projection now records weak allocation identities for its original World and
coordinate data. World capture uses the catalog's guard: a catalog built for another
World, or an unbound catalog, yields no World anchor. Weak coordinate capture is metered;
its guard requires a live original allocation and the current coordinate data's exact
allocation. Pointer addresses alone do not establish identity after expiration.

When both guards hold, the five checker reuse sites borrow the current request's identity
bindings. Those bindings come from the fresh identity producer or the already proven
assembly inputs. The borrowed carrier's Rust lifetime ends with those bindings; retained
projections own weak anchors rather than per-body copies or strong bindings handles.
Inference still compares complete body source and validates every captured version before
resolving bindings. Effect, reach, linearity and determinism retain their existing body
and summary dependency checks. A new World, different or expired coordinates, expired
World, unbound catalog or absent stable definition takes the complete owned projection
mapping path, including its current stable-key and coordinate checks.

The public tables and phase outputs remain independently owned. Only the temporary
mapping carrier is borrowed. Normal retirement charges its own bounded record; the
request's identity bindings still retire their complete payload at their existing owner
boundary. The owned mapping carrier admits its boxed fallback payload and retains the
full mapping retirement walk. This avoids storing a strong global bindings payload per
body or retiring that payload once
for every borrowed projection.

A direct full-module control compares borrowed and owned reconstruction with fresh table
results, including a conformance implementation. New allocation, expiration and unbound
controls pin the fallback; capture, transfer and retirement controls stop at every
admission and poll on ordinary failure, cancellation and panic. Empty-projection capture,
resolution and retirement cost 29 work/464 storage on the bound borrowed path and 55
work/1,104 storage on the unbound owned path, with exact and one-under controls. The
retention query observes projection World and coordinate weak anchors as two additional
owned-occurrence dimensions and consumes them in the ordinary bounds, floors and raw JSON.

This is compiler assembly engineering. Quiet release Tier A and Tier B qualification,
remaining public table materialization and retirement costs, applicable retained nightly
evidence and the owner's weekly declaration remain outstanding.

## 2026-10-09 immutable initial catalog facts

A catalog separates immutable initial facts from evaluated request state. The facts own
definition keys, initial definition versions, lookup buckets, the complete initial
constant-type vector and the World weak anchor. A request owns its evaluated version
replacements, evaluation epoch and mapping cache. Updating a constant replaces only its
request's version and resets that request's evaluation state; it leaves initial facts
unchanged. Lookup checks the request replacement before the initial version at the same
slot, with both lookups metered.

Retained assembly inputs capture initial facts only from a catalog constructed for
their actual live World. Reuse requires that World, the exact live coordinate allocation
and equality of every initial constant type, including nested types. Length changes,
type changes, a different or expired allocation, or an unbound catalog take the complete
constructor path. The existing declaration proof still establishes source acceptance
before attempting this reuse. Body source validation and every captured dependency
version remain checked. An identical immutable outline allocation can establish outline
equality directly; other allocations retain the complete atom comparison.

Fresh request construction admits its own replacements, evaluations and mappings and a
shared facts handle. Capturing, sharing, replacement and normal retirement retain full
accounting for the immutable payload and each request-owned replacement. No public table
or query result borrows the request. A conformance implementation edit compares actual
retained key and version allocations with fresh construction, alongside the existing
coordinate, binding and complete public table comparisons.

The ordinary retention query adds five owned-occurrence dimensions: initial catalogs,
catalog facts, initial version-vector handles, catalog World weak anchors and catalog
coordinate weak anchors. The walk counts actual reachable entries and weak handles even
after payload expiration, outside state locks, with checked increments and charged polls.
All thirty-three ordinary owner dimensions feed bounds, zero-allowance floors and raw
JSON. This source observation remains separate from applicable unattended qualification
and the owner's weekly declaration.

The [scale results](../../benchmarks/scale/RESULTS.md) retain the instrumented cost
diagnostics that motivated this split. Public table materialization, retirement and the
coordinated quiet Tier A/B matrix remain outstanding.

## 2026-10-09 checked map entry transfer

Table rebinding uses a single map entry probe to check whether a rebound key already
exists and, if it is vacant, insert its new value. Complete source key rebinding and range
checks remain before that probe. The temporary entry owns the key, so its key/pair
retirement is admitted before construction. Only a vacant entry constructs a value;
duplicate keys still refuse with invalidation. Capacity admission, metered key lookup,
value construction and full normal payload retirement remain in place.

The entry borrows a request-private map while constructing its value; no shared state
lock covers that work. A refused, cancelled or panicking value callback drops the vacant
carrier without inserting a key or value. Direct controls pin those outcomes, duplicate
target preservation and success at exact and one-under work/storage. The existing
rebinding admission/poll controls and fresh incremental comparisons cover the production
callers. The [scale results](../../benchmarks/scale/RESULTS.md) record the narrowed
diagnostic that motivates this change. Quiet Tier A/B qualification remains pending.

## 2026-10-09 scalar retirement producer

The next measured editor-preparation cost is retirement of body owners. The diagnostic
at `2dc0fac79cdde3f107005ec4c692f7e3755f48b0` separates 110 to 119ms of body retirement
from 21 to 26ms of retained assembly retirement on regular 100K input. Inspecting a
standalone scalar type had constructed and retired a temporary vector despite having no
children. The scalar producer now visits that type directly, charges the visit, polls
and returns its unchanged full payload retirement bill. Each owning consumer continues
to charge that bill. Complete container traversal and source/dependency validation keep
their existing paths.

The [budget record](compiler-budgets-2026-09-06.md#2026-10-09-scalar-type-retirement-inspection)
owns the exact scalar costs and failure controls. This change adds no retained graph
owner or public API. Existing assembly, definitions, transaction and fresh incremental
controls pass with the producer; public table materialization and the coordinated quiet
Tier A/B acceptance remain outstanding. The [scale record](../../benchmarks/scale/RESULTS.md)
owns the diagnostic conditions and raw attribution.

## 2026-10-09 immutable body retirement metadata

The producer derives a frozen inference body's complete normal retirement bill once,
before that body can publish, from the existing full walk of its identity, source,
frozen tables, projection, dependencies and optional constant type. One admitted scalar
slot stores that bill plus its own retirement unit. All fields stay private, with a
readonly key getter, and the record exposes no mutation after freezing.

Every retained body occurrence still pays the complete normal payload bill. Repeated
inspection now reads the immutable scalar with charged visits and a cancellation poll;
sharing a body never removes its payload charge. The actual final-retirement consumer,
one-under refusal and retained siblings are tested alongside producer capture, live
failure/cancellation/panic, overflow, coordinate fallback and fresh compilation. The
[budget record](compiler-budgets-2026-09-06.md#2026-10-09-immutable-inference-retirement-bill)
owns the precise producer and consumer arithmetic.

The added scalar is observed per occurrence under the existing active/spare archive
domain, after state locks are released. Its counter equals the inference-body and
frozen-body counters, including nested determinism handles and expired anchors. All
twenty-two semantic dimensions feed thirty-four ordinary floors, bounds and raw JSON.
The doc-hidden public counter struct gains that one field; its explicit literal and
active/spare comparison consumers require the corresponding field value. Historical
soak observations retain their original revisions. Public table materialization and
the coordinated quiet Tier A/B pass requirements remain outstanding.

## 2026-10-09 immutable phase retirement metadata

The four frozen linearity, effect, reach and determinism owners now use the inference
body's admitted scalar mechanism. Their producers derive the scalar from every existing
canonical field before publishing an Arc; their results and captured fields are private
and immutable. The [budget record](compiler-budgets-2026-09-06.md#2026-10-09-immutable-phase-retirement-bills)
owns the field order, scalar admission and complete per-occurrence retirement arithmetic.

Repeated archive inspection reads these scalars while normal retirement continues to
charge each full payload, including shared results and nested diagnostic body handles.
Source, World, coordinate and semantic dependency proofs still govern reuse. This change
does not reuse completed public module tables or change their public lifetime.

The active/spare observer adds four actual scalar counters outside state locks. Each
equals its phase owner count; all twenty-six semantic and thirty-eight ordinary dimensions
participate in floors, bounds and JSON. Exhaustive callers of the doc-hidden public
counter struct must add those fields. Historical observations stay revision-bound.
Public table production and the coordinated quiet Tier A/B matrix remain acceptance work.

## 2026-10-10 final integrated Tier A qualification

The clean integrated compiler at `0476ae39` completed all four release shapes and met
every regular 100K Tier A bound. The
[current compiler matrix](../../benchmarks/scale/RESULTS.md#2026-10-10-current-compiler-matrix)
owns the timings, memory, semantic reuse and identity counts, repeated edits, concurrent
clients, input checks, host conditions and retained record identities. The run exercises
the final immutable retirement metadata and retained owner observations; the independent
semantic controls remain their correctness evidence.

Earlier contended attempts remain separate non-qualifying records. Current Tier B and
applicable unattended qualification remain due. This record does not declare G-024 or
G-028 held; the owner makes those declarations in a batch.
