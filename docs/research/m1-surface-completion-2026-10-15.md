# M1 surface completion, 2026-10-15 to 2026-10-17

This implementation record covers the M1 rows implemented and tested in the completion
round that began on 2026-10-15: the six D17 forms, systems numerics and raw floats,
`Bytes`, effect rows in function types, error conversion through `ConvertsTo`, derived
`Transfer` with cancellation-atomic handoffs and visible crossing costs, the
prefix-typability query with position facts, derived JSON over an ordinary `std.json`,
the library gaps of G-056, the remaining runtime-observation and coverage clauses, and
the Core, interaction and documentation closure for all of them.
[STATUS.md](../../STATUS.md) owns current status and [ROADMAP.md](../../ROADMAP.md) owns
acceptance; this record binds evidence to source and names what remains. It declares no
row held.

Each feature reached `main` through one candidate at a time, and every candidate passed
the merge tier once: `cargo fmt`, three Clippy configurations, `cargo test --locked`,
the script tests, the lane check, the generated-reference check and the site check. The
retained tier manifests are the evidence of record for each revision. Test names below
are in `crates/wizc/tests/` unless another crate is named.

## Rows and evidence

| Row | Delivered | Evidence | Boundary |
| --- | --- | --- | --- |
| G-040 two-phase `inout` | The callee and ordinary arguments evaluate first, then exclusive access, overlap validation and the call; `xs.push(xs.len())` compiles; reads after a take and overlapping places stay refused | `check.rs` (`arguments_evaluate_before_exclusive_access_begins`), `vm.rs`, `concurrency.rs`, `native_agreement.rs`, `in_place.rs`; `tested` on the tree walker, VM and native tier; the later `a_failure_during_argument_evaluation_writes_nothing_back_natively` regression covers cancellation on the VM and native tier, and the tree walker refuses tasks by name | A closure written in an ordinary argument is checked conservatively against the held places. The native-tier panic case raises its panic through VM fallback |
| G-041 optional import aliases | `import std.fs` binds `fs`; collisions are `duplicate-import` and `import-name-taken`; `redundant-import-alias` is fixed by `wzi fix`; `missing-import-alias` retired; a rejected import is one mark answering values and types | `imports.rs`, `rename.rs`, `fixits.rs`, `queries.rs`, `check.rs`; the corpus, fixtures and rehearsal reconciled | none |
| G-042 `if let` and `while let` | Lowered onto `match` and `loop`; irrefutable patterns refused (`irrefutable-let-pattern`); cleanup, linearity and cancellation unchanged | `check.rs`, `vm.rs`, `resources.rs`, `concurrency.rs`, `fmt.rs`; Core rows in `[E-EXPR]` and `[E-STMT]` | Cancellation is tested on the VM, the backend that schedules tasks |
| G-043 labeled enum payloads | Positional or labeled per variant (`mixed-payload-labels` otherwise), shared labels in construction and patterns, shorthand and terminal `..`, derived traits, docgen, hover, rename | `check.rs` (`a_labeled_variant_takes_the_struct_rules`), `vm.rs`, `fmt.rs`, `rename.rs`, `docs.rs`, `traits.rs` | none |
| G-044 struct updates | `Type(..base, field: value)` with the base first and once, replacements left to right, opacity and linearity enforced, in-place reuse reported by `wzi explain-memory`; the rehearsal folds constants with the form (`generated/selfhost/src/fold.wzi`) | `check.rs` (`a_struct_update_starts_with_its_base`), `vm.rs`, `in_place.rs`, `memory.rs`, `selfhost.rs` | Replacing a linear field always refuses, because the base moves whole |
| G-045 ordering chains | One direction per chain, each operand evaluated once, short-circuit left to right; mixed directions keep `comparison-chain` | `check.rs`, `vm.rs`, `native_agreement.rs`, `fmt.rs`; Core row in `[E-EXPR]` | none |
| G-047 effect rows | `fn(A) -> B uses row` in stored and returned positions; rows ordered by inclusion with the stated variance; parameter callbacks stay capture-polymorphic; `retained` provenance kept apart from invocation; hover labels the position rule | `effects.rs` (paired programs through two generic layers, an alias, a returned closure and a module boundary), `check.rs`, `holes.rs`, `docs.rs` | `wzi fix` does not write rows; a call through a stored value counts every behavior facet |
| G-048 integers and bit operators | `Int8` to `Int128` and `Uint8` to `Uint128`, exact contextual literals, `& \| ^ ~ << >>`, trapping arithmetic, checked conversions, checked, wrapping and saturating families, `count_ones` | `float.rs`, `vm.rs`, `differential.rs`, `native_agreement.rs`, `native_translation.rs`, `check.rs`, `artifact.rs`; host-checked boundary tables at every width on every backend | 128-bit arithmetic and raw `%` run through attributed VM fallback inside native code; portable bytecode v1 refuses the domains; a literal receiver inside an overload probe keeps its default type |
| G-049 `Bytes` | One shared buffer with an offset and length behind `Value`; O(1) slicing; copy-on-write writes; indexing to `Byte`; endian reads, writes and pushes over every landed width; checked UTF-8 both ways; `to_bytes` on `List<Byte>`; `fs.read_bytes` and `fs.write_bytes` on every runtime driver; byte slice and copy counters; portable bytecode v1 refuses it by name | `bytes.rs` (every encoded width on the tree walker, VM and native tier, copy-on-write twins, retained slices, sends, byte files with an injected fault), `artifact.rs`; Core rule `[P-BYTES]` | No network module exists to carry a byte form; the native tier runs byte operations through attributed VM fallback (call-bounded views are G-077); a nested list literal is not a literal receiver |
| G-050 raw floats | `Float32` and `Float64` preserve bits in transport, canonicalize arithmetic NaN, convert to finite `Float` only through a checked conversion, have `to_bits`, `from_bits` and `total_key`, and no `Eq`, `Ord` or `Hash` | `float.rs`, `differential.rs`, `native_agreement.rs` | none |
| G-051 derived `Transfer` | A seventh derived trait: `Data` copies, transferable resources move, task-bound values are refused naming the part; `Task<T>` is linear when `T` is; `spawn` moves captured resources | `concurrency.rs` (an independent four-state model and sixteen handoff fixtures on the VM and the native tier), `resources.rs`, `check.rs` | Scoped delegation, foreign resources, supervision and actors extend the model at their delivery stages |
| G-052 send costs | `crossing_moves`, `crossing_copies` and `crossing_promotes` counters, a `crossed` observation event, `wzi explain-memory` reporting, the `large-send` lint; unique and aliased twins agree on values | `runtime_observations.rs`, `memory.rs`, `concurrency.rs` | `large-send` is syntactic and covers channel sends; promote reads zero because nothing promotes yet |
| G-031 prefix typability | `prefixTypability` through `serve`, both MCP eras and negotiated LSP completion: witnesses, lexical negative arguments, typed refusals, stale-revision refusal; `contextFor` gains authority, ownership, cleanup and suspension with explicit unknowns | `holes.rs`, `compiler_allocation_faults.rs`, `crates/wzi/tests/serve.rs`, `mcp.rs` and `lsp.rs`; paired latency development records in [benchmarks/scale/RESULTS.md](../../benchmarks/scale/RESULTS.md) | The original development runs met the latency bound at 100K lines and marginally missed it at 10K and on the rehearsal. The later witness change at `b378ffef` predicts a completion from a clean published program and validates it in one candidate check; fallback can take three. Quiet-host qualification of the current implementation remains pending |
| G-053 remainder | A `capabilities` catalogue query; hover, symbol and fit separation of `declared` and `inferred` | `authority_transition.rs`, `crates/wzi/tests/cli.rs` | none |
| G-054 M1 stage | Every observed park lies in a function with a static `suspend` fact; hover names cancellation delivery; profiler rows name absent sources; `wzi run --observations` documented | `runtime_observations.rs`, `crates/wzi/tests/runtime_observations.rs` | Native park observations are not checked against static facts |
| G-056 library gaps | Deque drains, `insert_if_absent`, `Desc.inner`, `Iterator<Item>`, Range `to_list`, `sum`, `count`, `all`, `last`, `reversed`, `to_set`; `unused-result` offers a `let _ =` edit | `prelude.rs`, `problems.rs`, `vm.rs`, `fixits.rs`, `traits.rs`; the graded records that use them | Graph algorithms were not extracted because no retained comparison uses a library one; `for` does not consume an iterator |
| G-057 error conversion | `try` converts a differing error through its one `ConvertsTo` conformance on the `Err` path, moving it once; `missing-conversion` and `ambiguous-conversion`; a local nominal interface argument owns a conformance | `traits.rs` (the crucible, cross-module, alias and container refusals, panic and cancellation with resources) | A resource-bearing error converts only when its cleanup is authority-free |
| G-058 remainder | Uncovered host failures, unexercised failure sites and the seed in the matrix report; `--tree-walk` with coverage refused by name | `fault_matrix.rs`, `coverage.rs`, `crates/wzi/tests/coverage.rs` | An uncovered case compares guest-visible facts only |
| Derived JSON (ADR-0027, ADR-0159) | `std.json` written in Wizzy and loaded from the embedded standard-source registry through the ordinary loading boundary; private codecs derived for the structs and enums of a module that imports it, so a program without the import pays nothing; one encoding per type, `{"Some": x}` only for an optional layer whose inner codec can emit `null`, exact integers to 128 bits, `Bytes` as an array of byte values, labeled variants and `as "key"`, path-aware errors with line and column, `missing-bound` naming the part; Core rules `[S-DERIVE]` and `[E-DERIVE]` | `traits.rs` (the serializer and decoder crucible, round-trip and expected-document tests, sixteen refusal fixtures), `imports.rs`, `concurrency.rs`, `resources.rs`, `corpus.rs`, `core_law.rs` | A type has an encoding only when its module imports `std.json`, which ADR-0027 does not say; map values and generic callers that reuse a written value need `Copy`; a private `Json` requirement called from a program reports `unknown-name` |
| G-029 and G-092 M1 stages | The cost model section in [design/memory.md](../design/memory.md); one owner and one close at every handoff under cancellation, panic, close, rejection and abandonment | `concurrency.rs` | Later stages extend the matrix at their delivery rows |
| G-120 and G-122 M1 stages | Core rules, elaboration and index rows for every form above; interaction cells IX-01, IX-02, IX-03, IX-04 and IX-08 classified and pinned | `core_law.rs`, [core-index.md](../formal/core-index.md), [interactions.md](../design/interactions.md) | none |

Defects found and fixed on the way: a tree-walker `continue` inside a match arm on a
linear scrutinee panicked; a module rename did not rewrite the module part of a type
import; an explicit import of an unknown module reported at every use instead of once;
the tree walker never closed a resource a terminal `..` omitted; joining a resource
result closed it twice; a sender cancelled while parked lost its value; a `_`
sub-pattern over a linear field closed at the end of its arm instead of when the pattern
bound, as [spec 12](../spec/12-resources.md) requires; `unknown-type` and `cannot-infer`
cascaded; a function whose scope waits for a spawned task carried no `suspend` fact; the
JIT referenced its field-path tables PC-relatively, which overflowed when code and data
pages landed more than 2 GiB apart; a body with an unread dictionary parameter was
treated as fully native and the native lowering panicked.

## What remains for the owner

- The sequencing amendment is applied as [ADR-0162](../decisions/0162-the-surface-batch-starts-on-the-implemented-interface-contract.md):
  the surface rows hold after G-046 and G-031 after G-028, and each is assigned to its
  lane. The rows above were implemented as prototyping under the program map while the
  record was prepared; their declarations wait on the foundation qualification.
- Inside `scope deterministic`, a channel left holding an effectful payload is reported,
  because the task that runs its close depends on the schedule. A task's leftover result
  no longer has that problem: under
  [ADR-0163](../decisions/0163-a-scope-owns-its-childrens-leftover-results.md) the scope
  owns it and closes it in its own task at exit, a handle cannot outlive its scope
  (`task-escapes-scope`, with a runtime backstop), and a deterministic scope admits
  effectful task results joined or not. The scope's reference to each result adds one
  retain and one release per task on the `green_fanout` memory workload; the next quiet
  gate re-measures the retained counters.
- The numeric spellings are frozen as spec 03 lists them, `for` does not consume an
  `Iterator` conformer, and a JSON encoding depends on the declaring module importing
  `std.json` ([ADR-0161](../decisions/0161-json-encodings-are-derived-where-std-json-is-imported.md));
  each stands until a program shows otherwise.
- Load-sensitive tests that failed under concurrent builds and passed alone.
- The status, roadmap, decision-status and claims sentences each row's evidence supports.

## 2026-10-24 Core rules against corpus admission

G-120's M1 stage requires Core rules, total elaboration, fixtures and index coverage
before each M1 construct enters an accepted corpus. For most of the constructs in this
record the order on `main` was the reverse: the example corpus admitted the construct on
2026-10-16 and Core stated it on 2026-10-17. The table pairs, from git history at `main`
`50183a7a`, the commit that first added each construct's rules or index rows to
[core.md](../formal/core.md) or [core-index.md](../formal/core-index.md) with the commit
that first added a program using it to the running example corpus (`examples/v0.1`,
`v0.2`, `v0.3` and `site`, whose goldens `corpus.rs` checks). Each commit is followed by
the first-parent commit of `main` that brought it there, with that commit's date.

| Construct | Core rules or index rows | First example-corpus program | Order on `main` |
| --- | --- | --- | --- |
| Fixed-width integers | `e7391b5e` (`Fixed(k)` domain, checked, wrapping and saturating families), via `9bd6e231`, 10-17 | `v0.3/checksums.wzi`, `5114e2e8`, on `main` 10-16 | Reversed |
| Raw floats | `e7391b5e` (`Raw(w)` domain), via `9bd6e231`, 10-17 | None; the fixtures arrived with `5114e2e8`, 10-16 | No corpus program; fixtures before Core |
| `Bytes` | `12477c4e` (`[P-BYTES]`), via `55426965`, 10-17 | `v0.3/archive.wzi`, `0039d53a`, via `55426965`, 10-17 | Same merge; the example precedes the rules inside the merged branch |
| Bit operators | `e7391b5e` (`& \| ^ ~ << >>` under `[P-PURE]`), via `9bd6e231`, 10-17 | `v0.3/checksums.wzi`, `5114e2e8`, 10-16 | Reversed |
| Interfaces | `f0ea9112` (item keys under `[E-PROGRAM]`) and `117e78a9` (`[S-CONFORM]`, `[S-ENTAIL]`, `[E-REQUIRE]`), both via `076633de`, 10-09 | `v0.3/interfaces.wzi`, `91ca9f0e`, via `076633de`, 10-09 | Held: same merge, Core commits first |
| Derived JSON | `60f9e966` (`[S-DERIVE]`, `[E-DERIVE]`), on `main` 10-17 20:21 | `v0.3/config_loader.wzi`, `e522dce0`, on `main` 10-17 15:44 | Reversed |
| Effect rows in function types | `e7391b5e` (function types carry a row), via `9bd6e231`, 10-17 | `v0.3/router.wzi`, `e12f7c1f`, via `863878ff`, 10-16 | Reversed |
| Two-phase calls | `e7391b5e` (two-phase `inout` in `[S-CALL]` and `[R-CALL]`), via `9bd6e231`, 10-17 | None by its own spelling; it relaxes calls every example makes. Its fixture arrived with `4648fd94`, via `2bd05e34`, 10-16 | No corpus program; fixture before Core |
| `if let` and `while let` | `e7391b5e` (`[E-EXPR]` and `[E-STMT]` rows), via `9bd6e231`, 10-17 | `v0.3/job_queue.wzi`, `eda3b4cf`, via `5cc89742`, 10-16 | Reversed |
| Struct updates | `e7391b5e` (`[E-EXPR]` row), via `9bd6e231`, 10-17 | `v0.3/settings.wzi`, `c18c0705`, via `2bd05e34`, 10-16 | Reversed |
| Ordering chains | Index row `expr.chain` in `eda3b4cf`, via `5cc89742`, 10-16; the `[E-EXPR]` elaboration in `e7391b5e`, via `9bd6e231`, 10-17 | `v0.3/job_queue.wzi`, `eda3b4cf`, 10-16 | Index row in the same commit; the rule reversed |
| `Transfer` | The T5 statement in `9312e088`, via `5cc89742`, 10-16; the structural predicate and one owner per handoff in `e7391b5e`, via `9bd6e231`, 10-17 | `v0.3/pipeline.wzi`, `9312e088`, 10-16 | Proposition in the same commit; the rules reversed |
| Read parameters | `a30e8c25` (the index's read-parameter section and rules), on `main` 10-23 18:04:02 | None; the fixtures arrived with `e8c53fdc`, via `198c0488`, 10-23 18:04:21 | Held: Core one first-parent commit earlier |
| Labeled enum payloads | `e7391b5e` (`[E-PATTERN]` and the labeled constructor in `[E-EXPR]`), via `9bd6e231`, 10-17 | `v0.3/settings.wzi` (`Problem`), `c18c0705`, via `2bd05e34`, 10-16 | Reversed |
| Optional import aliases | `e7391b5e` (a bare import binds its last segment, in `[E-PROGRAM]`), via `9bd6e231`, 10-17 | `eda3b4cf` rewrote `v0.1/read_file.wzi` and six other running examples to bare imports, via `5cc89742`, 10-16 | Reversed; `[E-PROGRAM]` already resolved imports in general |

Three constructs held the order: interfaces, read parameters, and `Bytes` within one
merge. Ten were admitted to the example corpus before Core stated their rules: fixed-width
integers, bit operators, derived JSON, effect rows, `if let` and `while let`, struct
updates, ordering chains, `Transfer`, labeled payloads and optional import aliases. For
raw floats and two-phase calls no example program uses the construct by its own
spelling, and their fixtures preceded Core. The gap ran from about five hours for
derived JSON to about a day and a half for fixed-width integers; every rule now exists, `core_law.rs` checks that each
surface key is indexed, names an elaboration rule of
[Core section 4](../formal/core.md#4-total-surface-elaboration) and has existing
fixtures, and no row is declared held. The order itself is not enforced by any test, so
this M1 clause stands as recorded history, not as a held precondition; whether the
reversal blocks G-120's M1 stage is the owner's decision.
