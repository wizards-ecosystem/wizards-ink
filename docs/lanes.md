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
owner, or the contributor the owner names here for a round. Naming a contributor here
delegates that role.

For the M1 completion round the integrator is the contributor working that round under the
owner's account, and is the release delegate
[ADR-0167](decisions/0167-the-integrator-declares-m1-rows-as-release-delegate.md) names for
M1 declarations. The delegation ends with M1.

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
| oracles | crates/wizc/tests/core_oracle.rs crates/wizc/tests/scalar_oracle.rs crates/wizc/tests/differential.rs crates/wizc/tests/properties.rs crates/wizc/tests/call_depth_oracle.rs crates/wizc/tests/core_reference/ crates/wizc/tests/shrink/ scripts/scalar_oracle_vectors.py docs/research/semantic-oracles-2026-09-05.md crates/wizc/src/vm/code.rs crates/wizc/src/vm/compile.rs crates/wizc/src/vm/compile/ crates/wizc/src/vm/memory.rs crates/wizc/src/vm/memory/ crates/wizc/src/vm/verify.rs crates/wizc/src/vm/verify/ crates/wizc/src/native.rs crates/wizc/src/native/ crates/wizc/src/artifact.rs crates/wizc/src/repl.rs crates/wizc/src/inventory.rs crates/wizc/tests/memory/ crates/wizc/tests/call_depth_reference/ crates/wizc/tests/native_fallback_cost.rs crates/wizc/tests/fixtures/embedded/programs/native_fallback_cost/ | G-023, G-048, G-050 | value walker-parts syntax ast-driver ast-parts lowering lowering-driver | G-023, G-048 and G-050 are held |
| spine | crates/wizc/src/db.rs crates/wizc/src/db/ crates/wizc/src/api.rs crates/wizc/src/api/ crates/wizc/src/compiler_control.rs crates/wizc/src/compiler_control/ crates/wzi/src/compiler/ crates/wzi/src/compiler.rs crates/wzi/src/edit.rs crates/wzi/src/lsp/ crates/wzi/src/lsp.rs crates/wzi/src/main.rs crates/wzi/src/mcp.rs crates/wzi/src/output.rs crates/wzi/src/queries/ crates/wzi/src/queries.rs crates/wzi/src/scaffold.rs crates/wzi/src/serve.rs crates/wzi/src/testing.rs crates/wzi/src/wire.rs crates/wizc/tests/incremental.rs crates/wizc/tests/retention.rs crates/wizc/tests/resilience.rs crates/wizc/tests/queries.rs crates/wizc/tests/docs.rs crates/wizc/tests/imports.rs scripts/compiler_memory_gate.py scripts/test_compiler_memory_gate.py benchmarks/scale/ docs/research/compiler-budgets-2026-09-06.md docs/research/compiler-owned-query-spine-2026-09-12.md docs/research/module-structure-plan-2026-09-12.md crates/wizc/src/check/ crates/wizc/src/project.rs crates/wizc/tests/traits.rs crates/wizc/examples/scale_bench.rs benchmarks/editor-retention/ crates/wizc/src/project/analysis.rs crates/wizc/src/project/materialize.rs crates/wizc/src/project/provenance.rs crates/wizc/src/project/provenance/ docs/research/compiler-owned-spine-2026-10-02.md crates/wizc/tests/fixtures/embedded/programs/authority/g053_manifest_rich_facts.wzi crates/wizc/tests/authority_transition.rs crates/wizc/tests/fixtures/embedded/programs/queries/g053_authority_transition_before.wzi crates/wizc/tests/fixtures/embedded/programs/queries/g053_authority_transition_growth.wzi crates/wizc/tests/fixtures/embedded/programs/queries/g053_authority_transition_ceiling.wzi crates/wizc/tests/fixtures/embedded/programs/queries/g053_authority_transition_unknown.wzi crates/wizc/tests/fixtures/embedded/programs/queries/g053_authority_transition_namespace_before.wzi crates/wizc/tests/fixtures/embedded/programs/queries/g053_authority_transition_namespace_after.wzi crates/wizc/tests/fixtures/embedded/programs/queries/g053_authority_transition_nominal_main.wzi crates/wizc/tests/fixtures/embedded/programs/queries/g053_authority_transition_nominal_effect.wzi crates/wizc/tests/fixtures/embedded/programs/queries/g053_authority_transition_forwarding_before.wzi crates/wizc/tests/fixtures/embedded/programs/queries/g053_authority_transition_forwarding_unknown.wzi crates/wizc/tests/fixtures/embedded/programs/queries/g053_authority_transition_behavior_before.wzi crates/wizc/tests/fixtures/embedded/programs/queries/g053_authority_transition_behavior_suspend.wzi crates/wizc/tests/fixtures/embedded/programs/queries/g053_authority_transition_behavior_unknown.wzi crates/wizc/tests/fixtures/embedded/programs/queries/g053_authority_transition_escape_before.wzi crates/wizc/tests/fixtures/embedded/programs/queries/g053_authority_transition_escape_stored.wzi crates/wizc/tests/fixtures/embedded/programs/queries/g053_authority_transition_overloads.wzi | G-024, G-028, G-031, G-047, G-053, G-057 | rename-api projection-api | G-024, G-028, G-031, G-047 and G-057 are held |
| runtime-tcb | crates/wizc/src/interp/ crates/wizc/src/project/loading/access/directory/ crates/wizrt/ crates/wizc/tests/memory.rs crates/wizc/tests/in_place.rs crates/wizc/tests/type_drop.rs benchmarks/memory/ scripts/miri_scope.py scripts/test_miri_scope.py | G-026, G-049, G-051, G-052 | allocator allocator-parts ci-workflow native-continuation | G-026, G-049, G-051 and G-052 are held |
| audit | evals/ docs/research/audit-suite-integration-2026-09-05.md | G-110 | none | G-110's M1 stage qualifies |
| surface | crates/wizc/src/syntax/ crates/wizc/src/ast.rs crates/wizc/src/ast/ crates/wizc/src/fmt/ crates/wizc/src/docgen.rs crates/wizc/src/explain.rs crates/wizc/src/naming.rs crates/wizc/src/naming/ crates/wizc/src/prelude.wzi crates/wizc/tests/fmt.rs crates/wizc/tests/explain.rs crates/wizc/tests/prelude.rs crates/wizc/tests/rename.rs crates/wizc/tests/vocabulary.rs crates/wizc/tests/fixtures/embedded/programs/fmt/ examples/ | G-046, G-040, G-041, G-042, G-043, G-044, G-045, G-056 | walker | G-046, the six D17 rows and G-056 are held |
| capability-model | crates/wizc/tests/capabilities.rs crates/wizc/tests/authority.rs | G-072 | none | G-072 is held |
| coverage | crates/wizc/src/runtime.rs crates/wizc/src/runtime/observations.rs crates/wizc/src/vm/coverage.rs crates/wizc/src/vm/mod.rs crates/wizc/src/vm/testing.rs crates/wizc/src/vm/fault_matrix.rs crates/wizc/src/vm/fault_matrix/tests.rs crates/wizc/tests/fault_matrix.rs crates/wizc/src/vm/exec.rs crates/wizc/src/vm/exec/ crates/wzi/src/observations.rs crates/wizc/tests/runtime_observations.rs crates/wzi/tests/runtime_observations.rs crates/wizc/tests/fixtures/embedded/programs/runtime_observations/ crates/wizc/src/vm/fault_matrix/bounds.rs crates/wizc/tests/fixtures/embedded/programs/coverage/fault_matrix_aggregate.wzi crates/wizc/tests/backend_artifact_store.rs crates/wizc/tests/backend_artifact_store/model.rs crates/wizc/tests/backend_artifact_store/oracle.rs crates/wizc/tests/fixtures/embedded/programs/backend_artifact_store/publication_after_failed_dependency.wzi | G-054, G-058 | cli-testing | G-054 and G-058 are both held |

The fuzzing lane retired on 2026-09-22 when G-025 held
([declaration](research/milestone-declarations-2026-09-22.md)); `fuzz/`, its runner and its
record returned to the owner. A launch lane is drawn and not activated: **launch** would
own `docs/launch/` without its two reserved files, `site/src/content/docs/`,
`site/src/pages/` and `README.md`, and work G-123, G-130 and G-131; activating it means
moving those three ids out of the parked table into a lane row. The dated assignments of
each round live in its task contracts and in the research record it produced, not here;
a transfer between lanes never declares a roadmap row held.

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

## Parked ready rows

A ready row is either assigned to a lane or parked here with the reason. Nothing ready is
left unaccounted for.

| Rows | Why parked |
| --- | --- |
| G-081, G-082, G-098 | Host, OS-seam and benchmark rows whose first evidence run is an owner-operated qualification rather than a contributor task |
| G-120 | Extending Core before a construct ships is a standing duty of the row that ships it, not a lane of its own |
| G-135 | The lane mechanism itself is owner work outside every lane; it holds when it is declared |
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
