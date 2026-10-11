# Contributor lanes

A lane is a set of repository paths one contributor may write, and the ready roadmap rows
they are working. Lanes exist so several contributors can work at once without two of them
editing the same file. This page assigns paths; it schedules nothing.

[ROADMAP.md](../ROADMAP.md) owns what is planned, in what order, and with what acceptance,
and its `Status` column says which rows hold. A row is **ready** when it is `open` and every
row it depends on is `held`, except the dependencies marked `(hold)`, which gate only its
declaration
([ADR-0149](decisions/0149-a-row-starts-on-its-design-and-holds-on-its-evidence.md)).
Only a ready row is assigned to a lane, so no lane builds on a design that is still moving;
the report lists the hold edges each assigned row still waits on. This page names row ids
and never restates a row.

The owner writes this page, as with ROADMAP.md and STATUS.md. It is the written form of the
scoped, revocable delegation [GOVERNANCE.md](../GOVERNANCE.md) already describes.

The **integrator**, the only contributor who updates `main`
([ADR-0150](decisions/0150-work-reaches-main-daily-by-reviewed-pull-request.md)), is the
owner. For the three-stream implementations authorized on 2026-10-07, 2026-10-09 and
2026-10-10, the Codex overseer is the delegated integrator. Naming a contributor here
delegates that role.

Run `python scripts/lanes.py` for the report: which rows are ready, which lane owns each,
and what is blocked behind what. Run `python scripts/lanes.py --check` for the gate, which
CI also runs. Run `python scripts/lanes.py --lane <name>` for the tracked files already
inside a lane, and `python scripts/lanes.py --covers <lane> <path>` to ask about one path,
including a file the task will create.

## What this page is not

It is not a lock. A lane's paths bound what a task contract **may** name; the contract, with
its exact paths and recorded digest, is what a review enforces
([CONTRIBUTING.md](../CONTRIBUTING.md#task-boundaries)). A path in no lane is not forbidden,
only ungranted: the owner may name it in one contract, which is how a task creates a file no
prefix covers.

It is not an issue tracker. It has no items of its own, no lifecycle, and no discussion, and
[ADR-0126](decisions/0126-stability-is-earned-in-stages.md) keeps the milestone tables the
work record until publication.

## Lanes

`Owns` lists repository-relative path prefixes, space separated. A prefix ending in `/` is a
directory and matches on segment boundaries; anything else is one file. A lane may **read**
anything; the prefixes bound what it may write.

| Lane | Owns | Rows | Holds | Exit |
| --- | --- | --- | --- | --- |
| oracles | crates/wizc/tests/core_oracle.rs crates/wizc/tests/scalar_oracle.rs crates/wizc/tests/differential.rs crates/wizc/tests/properties.rs crates/wizc/tests/call_depth_oracle.rs crates/wizc/tests/core_reference/ crates/wizc/tests/shrink/ scripts/scalar_oracle_vectors.py docs/research/semantic-oracles-2026-09-05.md crates/wizc/src/vm/code.rs crates/wizc/src/vm/compile.rs crates/wizc/src/vm/compile/ crates/wizc/src/vm/memory.rs crates/wizc/src/vm/memory/ crates/wizc/src/vm/verify.rs crates/wizc/src/vm/verify/ crates/wizc/src/native.rs crates/wizc/src/native/ crates/wizc/src/artifact.rs crates/wizc/src/repl.rs crates/wizc/src/inventory.rs crates/wizc/tests/memory/ crates/wizc/tests/call_depth_reference/ crates/wizc/tests/native_fallback_cost.rs crates/wizc/tests/fixtures/embedded/programs/native_fallback_cost/ | G-023 | value walker-parts syntax ast-driver ast-parts lowering lowering-driver | G-023 is held |
| spine | crates/wizc/src/db.rs crates/wizc/src/db/ crates/wizc/src/api.rs crates/wizc/src/api/ crates/wizc/src/compiler_control.rs crates/wizc/src/compiler_control/ crates/wzi/src/compiler/ crates/wzi/src/compiler.rs crates/wzi/src/edit.rs crates/wzi/src/lsp/ crates/wzi/src/lsp.rs crates/wzi/src/main.rs crates/wzi/src/mcp.rs crates/wzi/src/output.rs crates/wzi/src/queries/ crates/wzi/src/queries.rs crates/wzi/src/scaffold.rs crates/wzi/src/serve.rs crates/wzi/src/testing.rs crates/wzi/src/wire.rs crates/wizc/tests/incremental.rs crates/wizc/tests/retention.rs crates/wizc/tests/resilience.rs crates/wizc/tests/queries.rs crates/wizc/tests/docs.rs crates/wizc/tests/imports.rs scripts/compiler_memory_gate.py scripts/test_compiler_memory_gate.py benchmarks/scale/ docs/research/compiler-budgets-2026-09-06.md docs/research/compiler-owned-query-spine-2026-09-12.md docs/research/module-structure-plan-2026-09-12.md crates/wizc/src/check/ crates/wizc/src/project.rs crates/wizc/tests/traits.rs crates/wizc/examples/scale_bench.rs benchmarks/editor-retention/ crates/wizc/src/project/analysis.rs crates/wizc/src/project/materialize.rs crates/wizc/src/project/provenance.rs crates/wizc/src/project/provenance/ docs/research/compiler-owned-spine-2026-10-02.md crates/wizc/tests/fixtures/embedded/programs/authority/g053_manifest_rich_facts.wzi crates/wizc/tests/authority_transition.rs crates/wizc/tests/fixtures/embedded/programs/queries/g053_authority_transition_before.wzi crates/wizc/tests/fixtures/embedded/programs/queries/g053_authority_transition_growth.wzi crates/wizc/tests/fixtures/embedded/programs/queries/g053_authority_transition_ceiling.wzi crates/wizc/tests/fixtures/embedded/programs/queries/g053_authority_transition_unknown.wzi crates/wizc/tests/fixtures/embedded/programs/queries/g053_authority_transition_namespace_before.wzi crates/wizc/tests/fixtures/embedded/programs/queries/g053_authority_transition_namespace_after.wzi crates/wizc/tests/fixtures/embedded/programs/queries/g053_authority_transition_nominal_main.wzi crates/wizc/tests/fixtures/embedded/programs/queries/g053_authority_transition_nominal_effect.wzi crates/wizc/tests/fixtures/embedded/programs/queries/g053_authority_transition_forwarding_before.wzi crates/wizc/tests/fixtures/embedded/programs/queries/g053_authority_transition_forwarding_unknown.wzi crates/wizc/tests/fixtures/embedded/programs/queries/g053_authority_transition_behavior_before.wzi crates/wizc/tests/fixtures/embedded/programs/queries/g053_authority_transition_behavior_suspend.wzi crates/wizc/tests/fixtures/embedded/programs/queries/g053_authority_transition_behavior_unknown.wzi crates/wizc/tests/fixtures/embedded/programs/queries/g053_authority_transition_escape_before.wzi crates/wizc/tests/fixtures/embedded/programs/queries/g053_authority_transition_escape_stored.wzi crates/wizc/tests/fixtures/embedded/programs/queries/g053_authority_transition_overloads.wzi | G-024, G-028, G-053 | rename-api projection-api | G-024 and G-028 are both held |
| runtime-tcb | crates/wizc/src/interp/ crates/wizc/src/project/loading/access/directory/ crates/wizrt/ crates/wizc/tests/memory.rs crates/wizc/tests/in_place.rs crates/wizc/tests/type_drop.rs benchmarks/memory/ scripts/miri_scope.py scripts/test_miri_scope.py | G-026 | allocator allocator-parts ci-workflow native-continuation | G-026 is held |
| audit | evals/ docs/research/audit-suite-integration-2026-09-05.md | G-110 | none | G-110 is held |
| surface | crates/wizc/src/syntax/ crates/wizc/src/ast.rs crates/wizc/src/ast/ crates/wizc/src/fmt/ crates/wizc/src/docgen.rs crates/wizc/src/explain.rs crates/wizc/src/naming.rs crates/wizc/src/naming/ crates/wizc/src/prelude.wzi crates/wizc/tests/fmt.rs crates/wizc/tests/explain.rs crates/wizc/tests/prelude.rs crates/wizc/tests/rename.rs crates/wizc/tests/vocabulary.rs crates/wizc/tests/fixtures/embedded/programs/fmt/ examples/ | G-046 | walker | G-046 is held |
| capability-model | crates/wizc/tests/capabilities.rs crates/wizc/tests/authority.rs | G-072 | none | G-072 is held |
| coverage | crates/wizc/src/runtime.rs crates/wizc/src/runtime/observations.rs crates/wizc/src/vm/coverage.rs crates/wizc/src/vm/mod.rs crates/wizc/src/vm/testing.rs crates/wizc/src/vm/fault_matrix.rs crates/wizc/src/vm/fault_matrix/tests.rs crates/wizc/tests/fault_matrix.rs crates/wizc/src/vm/exec.rs crates/wizc/src/vm/exec/ crates/wzi/src/observations.rs crates/wizc/tests/runtime_observations.rs crates/wzi/tests/runtime_observations.rs crates/wizc/tests/fixtures/embedded/programs/runtime_observations/ crates/wizc/src/vm/fault_matrix/bounds.rs crates/wizc/tests/fixtures/embedded/programs/coverage/fault_matrix_aggregate.wzi crates/wizc/tests/backend_artifact_store.rs crates/wizc/tests/backend_artifact_store/model.rs crates/wizc/tests/backend_artifact_store/oracle.rs crates/wizc/tests/fixtures/embedded/programs/backend_artifact_store/publication_after_failed_dependency.wzi | G-054, G-058 | cli-testing | G-054 and G-058 are both held |

The fuzzing lane retired on 2026-09-22 when G-025 held
([declaration](research/milestone-declarations-2026-09-22.md)); `fuzz/`, its runner and its
record returned to the owner. A launch lane is drawn and not activated: **launch** would own `docs/launch/` without its two
reserved files, `site/src/content/docs/`, `site/src/pages/`, and `README.md`, and work
G-123, G-130 and G-131. Activating it means moving those three ids out of the parked table
into a lane row. The surface lane was drawn on 2026-10-01 with G-046's first task contract:
its interface implementation is the common base for the three streams authorized on
2026-10-07. The spine lane now owns the checker and query projections for G-028, and
the oracles lane owns WIR-M production and its runtime consumers for G-023. The
capability-model lane owns G-072; its exact task contract grants the new model and
fixture files. The compiler architecture page, specification chapters and Core documents return to
the integrator for the round's combined documentation update. These transfers leave the remaining surface paths with their
existing lane; no transfer declares a roadmap row held.

The next round, authorized on 2026-10-09, assigns G-023 source and transformation
invariants to oracles, compiler-state assembly and editor preparation to spine, and
G-058 execution coverage and the single-fault matrix to coverage. The test command
and VM test runner have separate modules. Oracles remains the single writer of
bytecode declarations, compilation and metadata remapping; coverage consumes the
compiler-origin failure catalogue. Execution defects found by an independent oracle
are handed to the execution owner for correction. Contracts keep exact file paths.
New coverage and reference files outside existing prefixes are granted by their
exact task contracts; the registry records them when their implementations land.

The M1 completion round authorized on 2026-10-10 starts with foundation acceptance.
The source contributor works G-046 through the surface lane, the semantics contributor
works G-024, G-028 and G-053 through spine, and the execution contributor works G-058
through coverage. The overseer integrates their reviewed changes. Exact contracts grant
the new fixtures and research updates outside existing prefixes. For the initial steps, the source contributor
held the interface tests and spine held the documentation generator for G-053. Later
surface rows still wait for G-046 to hold. This round declares no row held.

The next complete steps in that round assign G-053 callable facts and their editor
consumers to the semantics contributor through spine, and G-054 current-runtime
observations to the execution contributor through coverage. The source contributor
works the first eight integer-array comparisons through audit's G-110 assignment.
These are ready rows; neither the comparisons nor tooling opens the later syntax batch.
The integrator owns the combined tooling and concurrency documentation. The completed
interface-test and documentation-generator steps released their shared holds; coverage
held the run entry and shared builtin dispatch for the observation step.

Spine's CLI ownership names its existing files and module directories. Coverage owns
the implemented runtime-observation collector, run-report publisher, observation tests
and fixtures, together with the coverage-driver delegation hook. Spine owns the
documentation and import tests that consume callable
query facts. These exact grants repair the observed wrapper and retired-field failures;
no broader runtime or query ownership changes. The checked query frontends remain with
spine.

The following ready steps keep the three contributors independent. Audit expands the
comparison corpus by seventeen numeric-sequence algorithms. Spine delivers controlled
program, public-function and test manifests, with separate inferred requirements and
source-located callable declarations. Oracles corrects the demonstrated native integer-list
iteration copies under G-023; this supplies G-110 program evidence and does not start or
declare G-029. The completed observation step releases the run-entry and builtin loans;
spine owns the capabilities entry, and oracles holds only the execution file it changes.
The integrator owns authority, tooling and cost documentation. The implemented manifest
fixture belongs to spine; the native cost tests and their fixtures belong to oracles.
Their exact paths are registered above. Work may start from
the independently reviewed frozen predecessor while its merge qualification runs, but
publication still waits for that qualification. Builds stop for quiet-host measurements.
Existing foundation dependencies, evidence requirements and declarations are unchanged.

The next ready stages assign seventeen text-algorithm comparisons to audit, a
controlled authority-transition query and its consumers to spine, and aggregate
fault-matrix bounds to coverage. The completed native iteration and manifest-test
steps release their shared holds. Coverage owns the existing matrix implementation
and tests. Its execution-file grant covers the existing matrix-control initializer
and options test literal; dispatch, native execution, scheduling and guest ownership
remain outside that stage. Spine remains the only writer of the query catalogue and CLI entry.
The implemented authority-transition test and sixteen fixtures belong to spine; the
aggregate-bound module and fixture belong to coverage. Their exact paths are registered
above. Each task keeps its original contract and base.
The integrator owns the combined effects, authority and tooling documentation.

The next G-026 stage assigns the consumed unsafe-coverage registry and its tests to
runtime-tcb. The execution contributor holds only `native/continuation.rs` from
oracles, to classify the actual compiled-entry safety arguments; runtime code and
the existing helper tests are outside that edit. The semantics contributor reviews
the gate independently. The integrator owns the dated evidence update. Synthetic
coverage inputs test the gate and do not qualify current-source Miri or sanitizer
execution. Those unattended results remain required.

Quiet-host measurements are deferred while implementation and functional checks
continue. This changes scheduling only: predecessor and current-source performance
qualification remain required before the corresponding acceptance or declaration.
No other project's process or messaging is part of these stages.

The current-feature artifact-store stage assigns the ordinary application to audit and
the independent model, trace adapter, integration tests and incorrect guest to coverage.
The integrator owns the application README and combined research record; the exact
README carve-out below keeps it out of the source writer's grant. Application-dependent
checks use a recorded composition after the reviewed producer is integrated. Every
contributor retains the original base, exact paths and acceptance. These G-110/G-058
steps add no compiler primitive and waive no foundation, performance or owner gate.

## Shared surfaces

A surface is a path two lanes would otherwise both write. One lane holds it at a time.
`For` names the row the hold serves, and that row belongs to the holding lane.

A **carve-out** lies inside some lane's prefixes and is subtracted from it; `Held by` cycles
between a lane and `free`. A **loan** lies outside every lane and is granted to one; a
released loan is deleted, because a loan nobody holds changes no grant.

| Surface | Path | Why shared | Held by | For |
| --- | --- | --- | --- | --- |
| value | crates/wizc/src/interp/value.rs | G-023 migrates explicit operand moves and their value operations while runtime-tcb owns the heap beside them | oracles | G-023 |
| lowering | crates/wizc/src/lower/ | G-024 meters the lowering phases, G-023 adds per-pass invariant hooks to the same passes, and each surface row lowers its construct through them | oracles | G-023 |
| lowering-driver | crates/wizc/src/lower.rs | The lowering driver, for the same rows as the passes it drives | oracles | G-023 |
| allocator | crates/wizc/src/compiler_control/allocation.rs | Every budgeted path in the compiler charges through it, and G-026 owns its invariants and fault injection | runtime-tcb | G-026 |
| allocator-parts | crates/wizc/src/compiler_control/allocation/ | The allocator internals, for the same row | runtime-tcb | G-026 |
| ci-workflow | .github/workflows/ci.yml | G-026 adds the Miri and sanitizer jobs; the fuzz matrix jobs are the owner's since G-025 held | runtime-tcb | G-026 |
| native-continuation | crates/wizc/src/native/continuation.rs | G-026 closes the documented unsafe-coverage omission with compiled-entry safety classifications; oracles retains runtime behavior | runtime-tcb | G-026 |
| walker | crates/wizc/src/interp/eval.rs | The tree-walking reference backend executes each construct a surface row ships, while runtime-tcb owns the heap and native paths beside it | surface | G-046 |
| walker-parts | crates/wizc/src/interp/eval/ | G-023 aligns failed-writeback cleanup with the same delivery ownership state on the reference backend | oracles | G-023 |
| rename-api | crates/wizc/src/api/rename.rs | Rename matches every item and bound exhaustively, so each surface row that adds one edits it, while the spine lane owns the rest of the API layer | spine | G-028 |
| projection-api | crates/wizc/src/api/projection.rs | Hover and definition match every call target exhaustively, for the same rows | spine | G-028 |
| syntax | crates/wizc/src/syntax/ | G-023 checks source and lossless-tree invariants before publication | oracles | G-023 |
| ast-driver | crates/wizc/src/ast.rs | G-023 checks arena references and structural integrity | oracles | G-023 |
| ast-parts | crates/wizc/src/ast/ | The arena invariant implementation and iterative traversal | oracles | G-023 |
| cli-testing | crates/wzi/src/testing.rs | G-058 owns test command arguments and output; spine owns other CLI services | coverage | G-058 |
| backend-artifact-readme | evals/backend-artifact-store/README.md | The integrator assembles application instructions and evidence while audit owns the program source | free | - |
| native-iteration | crates/wizc/src/vm/exec.rs | G-023 corrects demonstrated native readonly-iteration materialization while coverage owns scheduling observations | free | - |
| manifest-tests | crates/wizc/tests/authority.rs | G-053 qualifies controlled manifest facts while capability-model owns the authority-model tests | free | - |
| interface-tests | crates/wizc/tests/traits.rs | G-046 qualifies hidden requirement dispatch while spine owns the checker tests beside it | free | - |
| effect-docgen | crates/wizc/src/docgen.rs | G-053 keeps inferred authority and declared ceilings distinct in generated documentation | free | - |

### Requesting and releasing one

A lane that needs a path outside its own grant stops and asks. It does not widen its own
contract; CONTRIBUTING.md already forbids that. The owner then adds a loan row or sets
`Held by` on a carve-out, adds the surface to the lane's `Holds`, and writes the task
contract. On acceptance the owner sets `Held by` back to `free` or deletes the loan.

A surface that stays held across several tasks is evidence that a boundary is missing. The
answer is a behavior-preserving split so each lane owns a file, not a looser rule.

## Progress consolidation, 2026-10-11

The owner requested complete branch consolidation, documentation cleanup and a release
of current progress. The integrator owns this bounded operation and reserved-record
updates. The source contributor supplies the branch and dirty-evidence inventory; the
semantics contributor supplies the research and effects reconciliation; the execution
contributor supplies the private release record. Their immutable exact-path contracts
and frozen source packets retain separate original bases and independent reviews.

The integrator reconciles previously incorporated branch histories, merges the three
outstanding dependency/action updates, integrates the reviewed documents, and qualifies
the combined source. The owner authorized the integrator's reviewed install-action
pin update; the `ci-workflow` hold remains with runtime-tcb for subsequent work. Root
remains the sole build and publication launcher. Evidence checkouts are preserved before
branch cleanup. This operation releases no other shared hold, activates no launch lane,
opens no gated implementation row and declares no milestone held.

## Parked ready rows

A ready row is either assigned to a lane or parked here with the reason. Nothing ready is
left unaccounted for.

| Rows | Why parked |
| --- | --- |
| G-081, G-082, G-098 | Host, OS-seam and benchmark rows whose first evidence run is an owner-operated qualification rather than a contributor task |
| G-120 | Extending Core before a construct ships is a standing duty of the row that ships it, not a lane of its own |
| G-135 | The lane mechanism itself is owner work outside every lane; it holds when the owner declares it |
| G-123, G-130, G-131 | Launch copy waits on the content it describes; the launch lane above activates when it does |


The theory track takes no lane. It gates nothing, its proofs are about artifacts rather than
files to edit, and `docs/formal/core-index.md` is already held as a surface.

## Reserved paths

No lane is ever granted these. Each is a record the owner alone changes, so a grant would
contradict the authority that makes it meaningful.

| Path | Why reserved |
| --- | --- |
| ROADMAP.md | Only the owner adds or moves a row |
| STATUS.md | The single current-state source |
| GOVERNANCE.md | Who decides, delegates, and releases |
| CONTRIBUTING.md | The contribution and task-boundary procedure a lane works under |
| AGENTS.md | The working standards a lane works under |
| CLAUDE.md | The tool-specific import of those standards |
| docs/README.md | The fact-ownership map |
| docs/lanes.md | This page: the record of delegation |
| docs/decisions/ | A record is accepted by the owner |
| docs/launch/claims.md | What may be said publicly |
| docs/launch/readiness.md | The release gates |
