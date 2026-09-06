# Batch 6 integration gate — 2026-09-01

> **Archived 2026-09-06.** A closed audit, kept for the trail. Its findings, schedules and next
> steps describe the state it examined and are not live instructions; the facts it settled
> are owned by the records it names, by [STATUS.md](../../../STATUS.md) and by the
> [roadmap](../../../ROADMAP.md). Start from the [documentation map](../../README.md).

This nonnormative report records the final adversarial integration pass over the language,
runtime, compiler queries, generated catalogue, self-hosting rehearsal, performance gate,
and public documentation. The accepted ADRs and normative specification remain law.

The audit began from clean commit
`b7b248ae86e93b9fd33917fdcb9c88740abd4fc3` and tree
`61d4ba70907b3438535d76919a2d90b8ec0099fd`. The fixes below form a later integration
tree, so retained measurements are identified by their actual source rather than
relabelled as evidence for that tree.

> **Superseded in part, 2026-09-02.** The P1 accepted-law gap this report carries
> forward, the unbounded drain at task finalization, has since been repaired. The rest
> is the record of its checkpoint.

## Verdict

**Proceed into v0.3, but do not start the v0.4 self-hosted compiler.** No known P0
correctness issue or interpreter/VM semantic divergence remains. The executable language,
query engine, CLI/protocol surfaces, native tier, portable scalar artifact, generated
catalogue, and rehearsal are coherent enough to begin the capability and packaging
tranche. The memory model is not yet closed: task finalization can synchronously drain an
unbounded deferred-drop queue, contrary to ADR-0018's per-turn budget. That accepted-law
gap and the lack of one full version of syntax and memory-model stability keep the v0.4
entry gate open.

This is not a public-release verdict. Wizzy remains experimental, pre-0.1, and available
only from repository source, with no published release artifacts.

## The language and guarantees at this boundary

Wizzy is a statically checked language for readable systems software. Its present
implementation combines value semantics and copy-on-write storage, rank-1 inferred
effects, structurally linear resources, six structurally derived operation traits,
result-typed ordinary failure, VM-hosted structured concurrency, typed holes, and a
query-oriented compiler. The register bytecode VM is the default evaluator; the tree
walker is the reference for the non-concurrent semantics it supports. Cranelift native
regions accelerate a covered subset and fall back to the same VM at explicit boundaries.

The following claims are supported now:

- checked `uses` contracts, compiler capture summaries, `wzi capabilities` reports, and a
  whole-program `wzi run --allow` authority allow-list;
- authority-free function signatures without conflating authority freedom with
  referential purity, state freedom, suspension freedom, termination, determinism, or
  certainty;
- structural resource ownership and common unwind behavior for normal exits, panics,
  cancellation, and process termination;
- one checked arithmetic and character-conversion law shared by the tree walker and VM,
  with native trapping arithmetic tested against the VM;
- byte-identical tree-walker/VM results for their shared non-concurrent corpus and
  semantics probes, while VM-only concurrency is run separately and the tree walker
  refuses it explicitly;
- a persistent compiler query engine used by the CLI, JSON-line service, LSP, and MCP.
  The service and MCP share the catalogue dispatch; LSP maps its advertised editor
  operations into the same engine rather than exposing every catalogue query;
- canonical scalar portable bytecode verified by the detached `no_std + alloc` runtime;
  this is not full-language or OS-adapter portability; and
- deterministic production scheduling under controlled inputs plus static checks for
  `scope deterministic`. Reproducible builds remain a v0.4 gate, and declared host effects
  and concurrency may still vary behavior.

Capability values, scoped grants, package resolution and approval, runtime attenuation,
stored function effect rows, the outer library ring, actors, tagged strings, a full
portable artifact, and a WebAssembly/component backend are not current guarantees.
Neither the compiler nor an empty authority row proves arbitrary source correct or pure.
The launch allow-list is not an OS sandbox.

## Defects found and resolved

### Completion, checking, and compiler-query parity

The audit found a connected family of checker/query defects. Several were only missing
editor answers, but the Map receiver duality included a P0 path: an invalid `V` read could
be accepted for an `Option<V>` entry and then panic in the VM. The retained repair fixes
the language-law boundary rather than special-casing LSP. The exact regressions were:

1. Public receiver functions from a type's home module were legal through ADR-0092 but
   absent from completion.
2. Leading-dot continuations, whitespace/trivia-separated operators, and true trailing
   member prefixes were not recognized consistently.
3. Optional chaining at `receiver?.` returned no members.
4. Mutable Map entries exposed only `Option<V>` reads and omitted legal `inout V` place
   candidates.
5. Repeated occurrences of one generic parameter were treated as independent wildcards.
6. Local, imported, and module-qualified enum type names omitted their variants.
7. Prelude type qualifiers (`Option`, `Result`, `ParseError`, and `Desc`) omitted their
   value members.
8. Qualified prelude constructors were absent in pattern position.
9. Same-named enum types and variants, including `Wrapped.Wrapped` and `Desc.Desc`, lost
   the distinction between type and value contexts.
10. A nullary same-name variant could hide valid UFCS, such as `Marker.label`; candidate
    selection was not sensitive to the requested member.
11. Real LSP buffers ending in an empty member expression could fall back to global
    completion.
12. Map-entry reads and places could assume the wrong `Option<V>`/`V` identity, accept an
    invalid read such as `m[k].len`, or route a bad call into a VM panic.
13. Nested Map places such as `outer[a][b].push(...)` lost their legal inout projection.
14. Struct constructors used as first-class values did not participate in UFCS calls.
15. Bound-aware member completion and receiver-local shadowing disagreed with call
    resolution.
16. Trailing and grouped recovery did not preserve candidate context for every expression
    shape.
17. Payload-bearing same-name enum constructors were missing from completion.
18. Ordinary receiver mutability was wrong for immutable bindings, rvalues, and captured
    places.
19. Generic receiver inference did not use the complete call: collection constructors,
    `None`, holes, expected results, generic constructors, overloads, callable fields, and
    ADR-0076 contextual inputs could therefore produce a different answer from checking.
20. Trivia after a completed field was confused with trivia after a member operator.
21. Module-alias completion leaked global or private answers and did not preserve the
    type-versus-value namespace.
22. An incomplete constructor qualifier did not form the correct union of a struct and a
    single same-name variant, or report the ambiguity of multiple variants.
23. A public alias could re-export a transitive private type import through completion.
24. Cross-enum collisions such as an enum named `Type` and `Other.Type` lost the requested
    namespace.
25. Synthetic generic constructor candidates used caller-rigid parameters instead of
    fresh inference variables.
26. Bound viability skipped the trait solver when leaves were unknown, admitting
    structurally impossible outer receiver types.
27. Direct and dot calls shared the wrong home-module search scope, leaking bare prelude
    collisions contrary to ADR-0092.
28. Module-qualified pattern completion mixed value-only members into a type qualifier.
29. Unknown home methods omitted the valid home-module names from typo suggestions.

The repair now uses the checker's call context, place analysis, namespace, visibility,
trait solver, and fresh generic substitutions when constructing candidates. The query and
LSP fixture matrices in `crates/wizc/tests/fixtures/embedded/`, the focused tests in
`crates/wizc/tests/queries.rs`, and `crates/wzi/tests/lsp.rs` pin each valid and invalid
case. An independent frozen semantic audit then passed 236 focused tests plus live
service/LSP and both-backend probes; invalid Map identities and rvalue inout calls were
diagnostics, not panics.

### Authority wording and query protocols

Compiler-facing text had turned “authority-free” into the stronger and false word “pure.”
The long explanation for an escaping function value, generated API documentation, the
empty `wzi capabilities` report, internal effect-checker terminology, and their exact tests
now name authority only and point to the separate semantic facets where useful.

The query module and living docs also claimed identical wire-level query catalogues across
the CLI, service, LSP, and MCP. The implementation intentionally maps a smaller editor
surface through LSP. Documentation now claims the actual invariant: one compiler-owned
query model and consistent mapped operations, with a shared service/MCP catalogue.

### Normative and living documentation

The integration pass reconciled these current-facing contradictions:

- The README and vision now use the canonical readable-systems positioning. Retired
  “best of Go, Rust, and Python,” “AI-first,” and human-versus-machine safety framing no
  longer appear as project claims.
- Current authority reporting and whole-program launch narrowing are distinguished from
  v0.3 capability values, package approval, scoped grants, and runtime attenuation.
- “Bare” function signatures mean authority-free, not pure. Automatic-reordering research
  requires the complete query-safe predicate plus dependency and alias checks.
- Ordinary failures use `Result`; panics remain for bugs. VM-only concurrency, controlled-
  input scheduler reproducibility, partial portable-bytecode coverage, and the six derived
  traits are all scoped explicitly.
- The differential gate is limited to shared non-concurrent semantics. Concurrency has an
  explicit tree-walker refusal and a separate VM outcome.
- `Heap<T>()` is now included as the fifth generic zero-argument collection constructor in
  the type specification.
- `wzi run` is documented with the VM default and `--tree-walk` reference selector. LSP
  and MCP are shipped frontends, not future work.
- The ROADMAP no longer calls builds reproducible today or omits I/O, filesystem,
  environment, and host effects from possible variation.
- `CONSIDERATIONS.md` is described as its own header defines it: a nonnormative recovery
  ledger and historical design-review record overridden by accepted ADRs and the spec. It
  remains intentionally excluded from the public site.
- Publication instructions distinguish a 1200 by 630 site Open Graph raster from a
  separate 1280 by 640 GitHub repository preview. Producing or publishing either is an
  external maintainer action, not a repository gate.

Historical evidence was not rewritten. Current pages link the newest retained benchmark
without pretending that its source commit is the later integration tree.

## Runtime and backend audit

The ownership, resource, type, string, arithmetic, collection, module, effect, and
concurrency adversaries passed across their supported paths. The broad all-target suite
includes use-after-move and close rules, unwind and cancellation, recursive types and
derivation cycles, malformed and hostile Unicode strings, trapping and checked integer
edges, tombstone/compaction/COW collection laws, semantic rename and continuation cases,
authority laundering, and structured-concurrency exits. The generated differential soak
covered 20,000 programs: 10,496 trapped by the language and every successful or trapped
case agreed, with no backend divergence.

Native and portable-runtime tests also held their stated subsets. Native fallback is part
of the architecture and is not presented as complete native lowering. The tree walker
does not support structured concurrency and refuses it; this is a deliberate documented
backend boundary rather than silent divergent behavior.

No known P0 correctness issue remains. One P1 accepted-law mismatch remains: at task
retirement, `TaskContext::finish` calls `drain_deferred_chunks`, whose final drain is
unbounded. Scheduler ticks use the accepted budget and all observed counters reach zero,
but those facts do not establish the latency bound. This must be repaired at the memory
engine boundary rather than documented as an alternate policy.

## Self-hosting rehearsal

The complete rehearsal consists of 10 Wizzy files, 2,360 lines, and 47 tests. Both the VM
and tree-walker rehearsal gates pass. Its source no longer contains local checked-
arithmetic helpers, `Int.min`/`Int.max` sentinels, doubled interpolation braces, or a
retained missing-primitive workaround. It calls the shared `checked_` arithmetic and
`code_point`/`character` primitives directly. All 32 embedded-source blocks use `raw`.

The lexer rejects hostile Unicode escape inputs as diagnostics, and the parser uses an
explicit 256-level nesting budget below the normative 4,000 guest-frame runtime limit.
Module aliases and qualified foreign calls are sometimes verbose but tolerable; current
home-module dot calls are used where they improve the source. No hard bootstrap primitive
or source-language blocker remains.

Classification at this boundary:

- hard bootstrap blocker: none in the rehearsal source or primitive set;
- serious friction: the repository-wide deferred-drop law gap and unproven syntax/memory
  stability, which block starting v0.4 rather than executing the rehearsal;
- ordinary convenience: library breadth and some module verbosity; and
- future optimization: expanding native and portable coverage where measurements justify
  it.

The rehearsal is therefore bootstrap-ready evidence, not permission to begin the real
self-hosted compiler.

## Generated catalogue

Every graded generated problem and formatter fixture passes through the public compiler
surfaces, and the applicable runtime catalogue agrees on both backends. The problems gate
retains exact expected output rather than treating successful execution as sufficient.
The collection, range, string, inference, prelude, and formatter migrations did not
regress the catalogue. Recently justified collection and method-call forms appear in
ordinary source without compatibility spellings; no additional language feature is
justified by the catalogue result alone.

## Retained performance evidence

The fresh retained schema-3 record is
[`benchmarks/memory/gate-2026-09-01.json`](../../../benchmarks/memory/gate-2026-09-01.json),
SHA-256 `5610e66aff43c53f3eae949de54f2a715991c3bca893f87f6d93c71a5e61b088`.
It was measured from the clean baseline commit and tree named above at
`2026-09-01T15:42:39.1502204Z`, on Windows 10.0.26200 x64 with a 13th Gen Intel Core
i7-13700KF, Rust 1.97.1, Go 1.27.0, and five samples. Output, exact counters, source and
artifact identities, and mechanically native hot paths matched; every row ended with zero
live objects.

| Workload | Wizzy median | Go median | Ratio |
| --- | ---: | ---: | ---: |
| allocation churn | 2.073365 ms | 2.647718 ms | 0.783x |
| unique COW mutation | 0.477832 ms | 0.382942 ms | 1.248x |
| shared COW mutation | 1.474214 ms | 4.089074 ms | 0.361x |
| 100k green-thread fan-out | 49.098833 ms | 57.484320 ms | 0.854x |
| one-million-node deep drop | 3.715179 ms | 16.437181 ms | 0.226x |
| same-frame reuse | 10.505383 ms | 7.042472 ms | 1.492x |
| list/map churn | 2.520614 ms | 1.940379 ms | 1.299x |

All seven project rows held the 1.5x gate. Same-frame reuse is only 0.008x inside it. This
is source-bound evidence from one machine, not a general speed, variance, cross-platform,
or “faster than Go” claim. Later Batch 6 changes affect compiler candidate-selection and
query code, tests, and documentation, not the memory/native hot paths or benchmark sources
bound into the record. The result does not repair or prove the task-finalization latency
law.

## Validation

The following commands passed on the integration tree or, where explicitly noted, on the
clean source-bound baseline before query/documentation-only edits:

- `cargo fmt --all -- --check`
- `cargo clippy --all-targets --locked -- -D warnings`
- `cargo test --all-targets --locked`
- `cargo test --doc --locked`
- `cargo test --locked`
- `cargo test --release --locked -- --ignored --nocapture` on the baseline: the 20,000-
  program generated differential soak and the full both-backend self-host rehearsal pass
- `cargo test -p wizc --test problems --locked -- --nocapture`
- 236 focused completion/query/checker/service/LSP regressions, followed by live
  service/LSP and both-backend semantic probes
- `cargo build --release --locked -p wzi`
- release `wzi fmt --check` and `wzi check --deny-warnings` over both accepted example
  corpora
- `cargo +1.95.0 check --all-targets --locked`
- `cargo clippy -p wizc --target wasm32-unknown-unknown --locked -- -D warnings`
- `cargo check -p wizrt --target x86_64-unknown-none --locked`
- documentation law, claim, link, spec-fence, and generated-API tests
- `pnpm --dir site install --frozen-lockfile`, example verification, formatting, type and
  content checks, production build, and internal-link validation
- `py -m unittest discover -s scripts -p "test_*.py"`
- the retained memory gate command
  `benchmarks/memory/run.ps1 -Samples 5 -RequireGate -Out benchmarks/memory/gate-2026-09-01.json`

Miri is unavailable for the repository's pinned Rust 1.97.1 GNU toolchain. A concurrent
root gate used installed nightly Miri 0.1.0 (`e7769602ac`, 2026-08-24) instead. The
following targeted evidence passed:

- `cargo +nightly miri test -p wizrt --test artifact --locked --
  --skip every_accepted_small_image_respects_the_verifier_at_runtime
  --skip every_single_byte_mutation_is_refused_or_canonical
  --skip instruction_budget_is_aggregate_across_bodies
  --skip validation_state_budget_is_aggregate_across_bodies` passed 21 of 21 executed
  tests. The four excluded cases enumerate 100,000 images, every single-byte mutation, or
  million-count budget fixtures; they pass natively but were stopped individually after
  long CPU-bound Miri runs.
- `cargo +nightly miri test -p wizc --lib interp::heap::tests --locked` executed all five
  raw heap allocator, reuse, and deferred-path tests successfully, then exited 1 because
  two deliberately immortal interned strings remain allocated. The exact rerun with
  `MIRIFLAGS=-Zmiri-ignore-leaks`, required by that immortal-literal design, passed 5 of 5.

This is targeted nightly evidence, not a full Miri-suite claim. `actionlint` is not
installed. These are explicit local limitations, and platform-specific CI is not claimed
as locally passed. External-link checks remain network observations rather than language
gates.

## Boundary decisions

### 1. Proceed into v0.3 capability and packaging work: yes

The tranche may assume the checked rank-1 capture and `uses` model, capture summaries,
current authority report, whole-program launch allow-list, persistent query/transaction
engine, runtime driver, scalar portable image, and source-bound native performance gate.
Those foundations have implementation and adversarial test evidence.

It must not assume capability values, scoped grants, package manifests or resolution,
approval persistence, runtime sandboxing/attenuation, stored effect rows, or the outer
library already exist. The deferred-drop finalization gap does not prevent beginning the
package tranche, but it should close early and must close before v0.3 exits.

### 2. Start the v0.4 self-hosted compiler: no

The rehearsal proves that the bootstrap subset is usable and that the earlier primitive
blockers are gone. It does not hold the ROADMAP's stability gate. Close the unbounded task-
finalization drain, complete the v0.3 package/capability gate end to end, and then observe
syntax and the accepted memory model unchanged through that full version. Re-run the
both-backend hostile-input rehearsal at the boundary before starting the real compiler.

Any accepted change that reopens source syntax or the memory ownership, representation, or
deferred-destruction law restarts the full-version stability interval. Package/capability
implementation alone does not restart it unless it changes one of those boundaries. This
is the decisive difference between continuing rehearsal work now and freezing a real
compiler into a still-moving language.

## Maintainer and publication dispositions

- Keep workspace crates at `0.0.x` until a language milestone exit gate closes. A release
  number names that gate (`0.1.0` for v0.1, `0.2.0` for v0.2, and so on), not marketing
  maturity; bump the workspace and literal inter-crate requirements together.
- If publication is authorized, publish in dependency order: `wizrt`, `wizc`, `wizrun`,
  then `wzi`. Publish each crate's first version manually, then configure crates.io
  Trusted Publishing for this repository and `release.yml`; keep the GitHub `release`
  environment's required human approval and store no long-lived registry token.
- Treat `workflow_dispatch` as a private rehearsal that spends no version. A `v*` tag is
  an irreversible public publication action. The intended crate names remain unreserved;
  no reservation, tag, release, or trust relationship was created by this gate.
- Keep the site unpublished until the v0.3 capability/package exit gate and launch
  readiness permit it. This gate originally recommended Cloudflare Pages, with GitHub
  Pages as the fallback. Before provisioning on 2026-09-05, Cloudflare's current guidance
  shifted new static sites to Workers Static Assets; the implementation therefore uses
  one asset-only Worker with GitHub Actions as its sole builder. The public domain is
  `https://wizzylang.org` with `BASE_PATH=/`. Do not enable two production deployments.
- Treat the current Learn, Reference, Concepts, Design, Project, and Community sections
  as complete repository-backed foundations. Installation, packages, release downloads,
  and deployment remain gated surfaces and must not imply artifacts that do not exist.
- Set repository description, topics, homepage, and any GitHub Discussions link only when
  the corresponding public surface is authorized and staffed. Two consenting private
  technical reviewers are preferred before launch but are not a hard gate.
- Keep `CONSIDERATIONS.md` as the nonnormative, historical recovery ledger its own header
  defines; do not publish it on the canonical site or use it to override accepted law.
- Keep the two publication raster sizes distinct: 1200 by 630 for site Open Graph metadata
  and 1280 by 640 for the GitHub repository preview.
- Do not publicly deploy or describe the repository as released from this gate. The v0.3
  capability/package exit evidence and the external domain/hosting decisions remain
  prerequisites for that separate maintainer decision.
- Preserve the retained benchmark as source-bound evidence. Do not relabel it for the later
  integration tree or generalize it beyond its recorded machine, sources, and samples.
