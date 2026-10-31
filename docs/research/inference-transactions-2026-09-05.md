# Inference transactions, 2026-09-05

This is the implementation and evidence record for [G-021](../../ROADMAP.md#m1-foundation-repair-and-the-final-pre-baseline-surface),
not a new language decision or a foundation-baseline declaration. The invariant implements
[ADR-0070](../decisions/0070-dot-call-viability-is-input-local.md): candidate constraints,
diagnostics, captures, and contextual state do not escape the candidate that produced them.
[ADR-0120](../decisions/0120-shadowing-yields-a-call-it-cannot-take.md) continues to define
candidate tiers, and [ADR-0121](../decisions/0121-an-inferred-type-has-a-ceiling.md) continues
to define the type-size refusal. No syntax or migration rule changes.

## Defect and ownership repair

The previous checker maintained independent field lists in `Checker`, `Checkpoint`,
checkpoint creation, and restoration. `reported_type_size`, recovery maps, recovered
binding uses, and binder context were outside that list. Iteration-slot insertion wrote
directly into a module side table without an undo entry. Scope and loop restoration
assumed that every speculative path had already balanced its scopes and bodies.

The repair has three cooperating owners:

- [`inference_checker!`](../../crates/wizc/src/check/infer.rs) declares checker state and
  generates its checkpoint, restoration, commit, settlement assertion, and test comparison
  from the same field list. The separate input section accepts immutable references only.
  A new mutable field requires an explicit state policy when it is declared.
- [`Journal`](../../crates/wizc/src/check/transaction.rs) owns module tables, body contexts,
  and recovery maps/sets. Reads borrow the underlying value; writes use journaled map,
  set, vector, or field operations. Its finalization access refuses an open transaction.
  Append-only inference buffers expose reads and append operations. A new side table uses
  the same journal API; there is no side-table-specific undo enumeration to extend.
- [`Transaction`](../../crates/wizc/src/check/infer/transactions.rs) owns the single-use
  checkpoint and enclosing candidate. The inference continuation driver retains these
  owners in a LIFO vector while work is suspended. Its borrowing `Running` guard rolls
  back every remaining owner before queued work is destroyed during unwinding. Normal
  completion also closes every scope, including early candidate exits. A nested commit
  retains undo entries for its parent, and only the outer commit releases them. The
  unifier participates in the same boundary with checked nesting depth. The synchronous
  test harness uses `InferenceTxn`, a borrowing guard over the same transaction owner.

Candidate-probe state uses scalar and length checkpoints. An inner candidate moves its
enclosing candidate into the transaction until it closes. This preserves the existing
taint history without copying it at each nested boundary, as ADR-0070 requires.
The candidate and unifier checkpoint constructors destructure their state exhaustively,
so adding internal state requires updating its policy rather than silently omitting it.

Lexical use recovery remains an explicit input walk. A probe returns its viability and
observed uses as data; it does not apply its speculative mutations to the caller. The
chosen call and the existing ambiguity/marked-input recovery paths apply the observations
they require after the transaction has closed.

## Retained checks

The [checker transaction tests](../../crates/wizc/src/check/infer/tests.rs) compare every
declared checker field with a separately initialized checker. The comparison is generated
from the state declaration, and complete `ModuleTables` values compare structurally,
including diagnostics, inferred and resolved types, bindings, bodies, closures, and
iteration slots.

The [continuation tests](../../crates/wizc/src/check/infer/walk/tests.rs) apply the same
comparison to suspended transactions and compare production candidate scheduling with
the synchronous reference probe across the seeded candidate orders.

| Check | Evidence |
| --- | --- |
| Early returns and unwinding restore all state | Six interruption positions span unifier writes, local-use/cell updates, opened scopes and bodies, captures, parameter names, side tables, pending obligations, recovery state, and scalar flags |
| Nested ownership | Inner commits remain undoable by the outer rollback; inner rollback preserves an outer commit; an inner candidate restores its enclosing candidate |
| Candidate order | 64 deterministic seeds shuffle four call candidates; every synchronous reference probe leaves the checker equal to a fresh peer; the production continuation probes produce the same viable candidates and restore the same state; committing the input-compatible candidate produces equal final module tables |
| Suspended transactions | Six interruption positions also run through the production driver with committed inner scopes; early completion and unwinding through an open candidate restore every checker field |
| Deep candidate ownership | 8,192 suspended candidate scopes close on an ordinary thread, restoring the enclosing history allocations and local-use state |
| Real inference mutations | The [candidate fixture](../../crates/wizc/tests/fixtures/inference-transactions.wzi) exercises contextually typed closures, captures, mutating iteration, ordinary iteration slots, bindings, and rejected input types |
| Type-size diagnostic regression | A rejected oversized inference cannot suppress the later committed `type-size-limit` diagnostic |
| Candidate-history cost | Nested ordinary and candidate transactions retain both taint-history allocations across repeated probes |
| Generic journal rollback | 64 seeds each execute 256 map edits through alternating nested commit and rollback, comparing against independent cloned-map snapshots |
| Unwind timing | A panicking extension iterator leaves no appended entry after rollback; a panicking field update restores its before image; a panicking snapshot clone cannot remove a stack entry; finalization cannot bypass an open journal |

The focused checker tests and the overload, hole, trait, and in-place integration suites
are the executable acceptance gates for this slice. The final workspace gate remains
the repository's format, Clippy, and Cargo test sequence; its result belongs to the
preparation record for the revision that runs it.

After the complete call, method, constructor, pattern, and probe continuation conversion,
`cargo test -p wizc --lib --locked check::` passed all 82 selected tests. The overload,
hole, trait, and in-place integration suites passed all 121 tests. A canonical comparison
of every module side table and diagnostic preserved all 1,125 original source-file
snapshots; the current corpus also contains two newly added overload fixtures. The
temporary snapshot generator was removed after comparison. The continuation checkpoint
retains its stack-depth and parity evidence in the compiler stack record.

## Limits of the evidence

The seeded checks establish retained, deterministic regressions and state comparisons;
they are not an exhaustive proof over all legal programs. They do not replace G-023's
independent semantic oracles, G-025's permanent fuzz matrix, or G-028's scalability gate.
This slice does not complete G-020's compiler-stack repair, G-022's semantic module split,
the remaining M1 surface, or any public-launch gate.

That limit is dated at the slice's own checkpoint. The
[module ownership section](#module-ownership-after-the-transaction-repair) below was
added afterwards and records the checkpoints that completed G-022's decomposition;
the sentence above is not withdrawn, it describes the earlier state.

The journal avoids cloning accumulated module tables and checker bodies at each probe
entry. Removed stack entries are retained for undo, scalar/context snapshots are copied,
and each journaled mutation carries an undo entry until its owning transaction closes.
The existing deep and wide collision tests remain necessary checks on this cost model.

## Module ownership after the transaction repair

G-022 keeps the checker as the aggregate transaction registry and the continuation driver
as the execution owner. Checkpoint `0cd0e95f900394a92a9ee53980b1761e4f083caf` consolidates
deferred derived-trait, interpolation, discarded-result and hash-membership obligations
behind one append-only owner and evaluator used by both candidate probes and committed
finalization. The aggregate registry declares its rollback policy once. Finalization
retains discarded-result, interpolation, hash-membership and bound diagnostic order;
candidate taint, missing-input and potential-failure precedence are unchanged.

The [retained checkpoint evidence](artifacts/inference-obligations-0cd0e95/archive.json)
includes six focused tests, 1,460 passing workspace tests and three existing ignored
tests, plus clean formatting and all-target Clippy. A real generic-lookup regression
preserves a mixed prefix of obligations while removing only bounds added by that lookup.
Two independent static reviews found no blocking defect.

Complete module tables match for all 947 committed embedded program fixtures, checked
individually with the prelude. The common before/after payload and temporary comparison
harness are retained. This is a different population from the earlier 1,125-source
comparison: it excludes project graphs, prelude tables, templates and acceptance examples.
The full integration gate is separate evidence for those paths. These checks ran on
Windows GNU and do not replace the pending platform matrix.

Checkpoint `f31e56c459b662aff5f837209ac2a5c08fe95c12` adds the operation-local exclusivity
owner. It borrows the AST and checked tables, resolves storage paths, walks accesses
through the shared child inventory, and returns ordered diagnostics for the checker's
journal. Public `infer::Seg`, own-path exemptions, storage identity, diagnostic order and
G-040's existing boundary are preserved. Nine focused tests cover overlap, source order,
shadowing, nested rollback and 20,000-deep ordinary-thread traversal.

Its [retained gate](artifacts/inference-exclusivity-f31e56c/archive.json) records clean
formatting and all-target Clippy, 1,469 passing workspace tests and three existing ignored
tests. Two independent reviews found no blocker. All 947 complete module-table snapshots
remain byte-identical to the obligation checkpoint, with the same population limits.
These two ownership checkpoints are integrated into the working branch. Algorithm
results retain the source provenance recorded with each run.

Checkpoint `4304c3d8e593e76b7ab1c9238d0c062f1ed5cba8` completes the bounded hole-fit
owner. The checker consumes resolved candidates and returns ranked choices; `api`
retains session lookup, cursor insertion and public response construction. Wildcards,
exact effect membership, enclosing-name exclusion, refinement arity, stable ties,
name order and the final 20-result cap are preserved. The shared selection predicate
runs before API type lookup and is reused defensively by the owner. Independent review
identified and removed extra lookup/cloning for excluded candidates; admitted candidates
repeat the cheap predicate, and no cost-parity claim is made.

Its [retained archive](artifacts/inference-holefits-4304c3d/README.md) binds the seven
tested source copies to the committed blobs, complete gate logs, the query harness,
self-contained inputs and exact common output. Formatting and all-target Clippy pass;
the full gate records 1,485 passed, none failed and three existing ignored tests.
Nine focused owner tests and 22 public-hole tests cover the policy boundaries and retain
the ordinary-thread 20,000-deep shape regression. The failed fixture-organization gate
and successful implementation before the review follow-up remain archived separately.

All 953 before/after query payloads are byte-identical: complete `holes`, `fits`,
`context_for` and diagnostics for 950 standalone embedded programs, one layout fixture
and two generated ranking cases. The population includes 29 written holes and four
explicit cursor queries, three answered. All 951 committed input texts match the base
`1c23e98` Git blobs as UTF-8 bytes. This is distinct from the 947 ModuleTables population;
it claims no project-graph, runtime, performance or cross-platform equivalence. The
parent independently reviewed final source, input, output and log identities before
integration. No broader M1 or public-launch gate is declared held.

Checkpoint `d77e508ef8f2fbda79ffa7e744e349696a9b6c5c` gives candidate probing and
recovered observations one owner. `Probes` owns candidate state, recovery journals and
observed-use history behind one composed transaction snapshot. Operation-local
`Recovery` returns an ordered source/declaration report without importing the checker
or continuation driver. Its [archive](artifacts/inference-probes-d77e508/README.md)
retains 1,492 passing Rust tests and exact before/after table equality across 956 cases.
The additional report buffer has no allocation or performance parity claim.

Checkpoint `056b71c70a6c3a9e16afa5b1300d569c4a00b884` gives ordinary pattern binding
one operation-local owner for binder mode, nominal helpers and continuation work.
Its separately reviewed repair checks both added and missing alternative names and
preserves inherited binding slots through nested alternatives. The
[pattern archive](artifacts/inference-patterns-056b71c/README.md) separates the mechanical
extraction's 1,489-pass gate from the final 1,496-pass gate. It retains both original
fixture-filename captures and corrected canonical-name captures; no old evidence is
silently replaced.

The [combined checkpoint](artifacts/inference-owner-combined-1294c4d/README.md) applies
both reviewed changes to preparation base `1294c4d`. Its independently reviewed
composition passes formatting, all-target Clippy and 1,503 Rust tests, with three
existing ignored tests. All 956 canonical cases match the accepted pattern-final
payload exactly, including 1,918 module/prelude table references and syntax diagnostics.
Against the canonical baseline, only the existing mismatched-name fixture gains its
missing-binding diagnostic. Compiler input maps remain stable through the gate and
the temporary comparison harness is removed afterward.

G-022's existing ownership decomposition is implemented and locally tested in that
combined source. Conservative recovery binding remains distinct from ordinary pattern
binding; unifier type marking remains distinct from source/probe observations; wildcard
hole-shape matching remains distinct from finite overlap unification. User-declared
interface obligations are G-046 under ADR-0133. G-020's required platform evidence and
G-023 through G-028 remain open. The local Windows GNU evidence does not open the
surface batch or declare M1, Foundation or public-launch acceptance held.

G-021 and G-022 were declared held on 2026-09-06
([declaration record](milestone-declarations-2026-09-06.md)).
