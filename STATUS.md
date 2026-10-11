# Wizzy status

This page records implemented behavior, limitations, and evidence for the current tree.
[ROADMAP.md](ROADMAP.md) owns planned work and sequence; the accepted
[decisions](docs/decisions/) and [specification](docs/spec/) govern both.

<!-- status:start -->
Wizzy is **experimental, pre-0.1, source-only, and not for production use.** The workspace version is `0.0.1`, the repository is private, and there are no released toolchain artifacts or published site.

| Fact | State | Evidence |
| --- | --- | --- |
| Program milestone | M0 (law reconciliation) held on 2026-09-06 ([declaration](docs/research/milestone-declarations-2026-09-06.md)); M1 (Foundation repair) in progress; no later milestone is declared held | [ROADMAP.md](ROADMAP.md#program-map) |
| Root capability | A permitted launch hands `fn main(caps: Caps)` an unforgeable root; nothing narrows it below the entry and no standard-library operation takes one, so authority below the entry is still ambient | [ADR-0123](docs/decisions/0123-a-root-grant-is-what-was-checked-and-permitted.md) |
| Self-hosting | Does not exist; `generated/selfhost/` is a rehearsal that runs on both backends, not a compiler that builds the compiler | [readiness record](docs/research/self-hosting-readiness-2026-09-01.md) |
| Packages | Not built: no resolver, lockfile, registry, or build plugins, and no manifest; `wzi new` writes none because nothing would read one | [ROADMAP.md](ROADMAP.md#m2-authority-package-and-interop-vertical-slice) |
| WebAssembly and native | Neither foreign boundary exists; CI compiles `wizc` for `wasm32` as a target only, and the native C-ABI boundary is accepted but unbuilt | [ADR-0128](docs/decisions/0128-there-are-two-foreign-boundaries.md) |
| Multicore | One host thread; the scheduler is single-threaded and schedule-deterministic, which is a property of this scheduler, not a language guarantee | [ADR-0135](docs/decisions/0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md) |
| Graph domains | Accepted and unbuilt; the ordinary heap stays acyclic and there is no cycle collector | [ADR-0131](docs/decisions/0131-identity-lives-in-an-owned-graph-domain.md) |
| Proofs | T1 through T7 are `specified`; none is `argued` or `mechanized` | [formal design](docs/design/formal.md) |
| Release | Private [progress snapshots](docs/research/progress-release-2026-10-11.md) distribute source and evidence only; no supported toolchain release or deployed site; `wzi`, `wizc`, `wizrt`, and `wizrun` have `0.0.0` name reservations | [registry status](STATUS.md#release-readiness) and [launch readiness](docs/launch/readiness.md#gate-2-public-preview) |
<!-- status:end -->

A crate version, when one is spent, names the completed gate it corresponds to rather
than a maturity claim ([tooling](docs/design/tooling.md)).

## Implemented and tested

| Area | What holds | Where it stops |
| --- | --- | --- |
| Core language | The v0.1 and v0.2 surfaces run, format, and check | An experimental implementation, not a stability promise |
| Tree walker | The reference interpreter | Shared non-concurrent subset only; it refuses concurrency explicitly |
| Bytecode VM | The default runner for `run` and `test` | Where structured concurrency lives |
| Independent semantic checks | Mathematical integer expectations and bounded Core references cover calls, control, snapshot captures, owner delivery, cleanup and suspension. Structural, initialization, ownership and borrow validation surrounds ownership optimization. Pointwise primitive facts check typed operands, annotations, returns and ordered call seating. Debug source, memory-rewrite and native preparation/join inspections and a finite complete-native arithmetic/control domain are implemented and tested | [Selected conformance and sensitivity evidence](docs/research/semantic-oracles-2026-09-05.md) and [pass contracts](docs/design/compiler-architecture.md#pass-contracts); unknown projected and producer-classified representations remain a trust boundary. The references admit named finite subsets; suspension observations certify a bounded protocol, and translation checks do not prove arbitrary native code. G-023 still needs the combined gate and declaration |
| Interfaces | Explicit `interface` and `conform` declarations, coherent conditional conformance, UFCS requirements and authority ceilings; the eight interface crucibles run on the applicable backends | [Implementation and tests](docs/research/explicit-interfaces-2026-10-02.md); G-046 remains open pending its hold dependencies and declaration. The prelude has `ConvertsTo`; implicit error conversion by `try` remains G-057 work |
| Effects | Rank-1 inference across the call graph; `uses` checked both ways | Effect rows in stored function types are M1 work |
| Authority | Compiler-computed report; whole-program `--allow` and `--deny-all` narrowing at launch, for `run`, `test` and `repl`; the root `Caps` it authorizes handed to `fn main(caps: Caps)` | Attenuation, scoped grants, capability-taking primitives, and package approval are M2 work |
| Resources | Structural linearity, one unwind, derived reverse-order cleanup; every deferred-drop drain keeps the per-turn bound, teardown included, through synthetic teardown turns | No standard-library resource handles; some data positions stay forbidden |
| Concurrency | Green tasks, scopes, channels, cancellation, deterministic simulation | One host thread; no shared mutable state; VM only |
| Collections | Insertion-ordered maps and sets over one tombstoned representation | Maps never reach the native tier by design |
| Tooling | Every command in the [CLI reference](site/src/content/docs/reference/cli.md); `wzi --help` at the same revision is the fact | No released editor integration |
| Editor publication | Prepared updates publish all affected programs and authoritative buffers together; dropped candidates preserve the published revision | [Verified input reuse and rollback](docs/research/editor-publication-2026-09-05.md); configurable editor and query operations enter [declared compiler limits](docs/research/compiler-budgets-2026-09-06.md). Completed and partially completed checker results have tested producer-side cleanup admission. Request-scoped query answers, active request-error messages, recoverable load failures, and semantic rename rejections use controlled normal retirement at their publication or conversion boundary. The language server cancels withdrawn requests and bounds queued frames and bytes without blocking cancellation. Shared services admit aggregate program, module, text and buffer state before publication; LSP file authorities are local-only. The [historical soak](benchmarks/editor-retention/RESULTS.md) covers twelve input, trait and arena dimensions at its named revision. The current ordinary gate covers twenty-six semantic and thirty-eight ordinary owner dimensions, including one retirement-bill scalar per owned inference, linearity, effect, reach and determinism result, with flat byte and owner floors across seven workloads; applicable retained soak and memory qualification for these expanded observations remains outstanding |
| Portable bytecode | A verified, budgeted scalar v1 contract and detached runner; the [Wizard's OS scalar handoff](docs/research/wizards-os-scalar-handoff-2026-09-10.md) is prepared for source-bound qualification at one pinned reachable revision | The remote two-clean-build comparison, Wizard's OS adapter, target ABI result, full-language compatibility, OS gate, G-082, and Foundation Gate 1 remain open |

CI defines accepted-example checks for Linux, macOS and Windows, with an additional
Ubuntu CLI check and a nightly differential/rehearsal soak. The
[latest local gate](docs/research/milestone-declarations-2026-09-06.md#the-gate)
passes on Windows GNU and on Linux under WSL; macOS has never been exercised. Inspected
hosted jobs were refused before any step ran because of account payment/spending
restrictions; hosted platform qualification remains open.

## Implemented but experimental or incomplete

- **Native tier.** Cranelift lowering executes hot regions and is covered by
  VM/native differential tests, but there is no user-facing native-output command.
- **Query spine routing.** The CLI and the shared service both run on the persistent query
  spine, with atomic preparation/publication. Under
  [ADR-0143](docs/decisions/0143-the-compiler-owns-its-incremental-state.md) the spine is
  the compiler's own, behind the same facade: the inputs are records in generational
  arenas under roots, the phase and whole-program check results live in those records'
  cells, a session's versions sit under its own roots, and Salsa is no longer a
  dependency.
  Dependency-validated constant, function and test inference reuse is `implemented`
  and `tested`: an edit with unchanged external outlines reuses unrelated bodies,
  rebinding their facts into the current program
  ([record](docs/research/compiler-owned-spine-2026-10-02.md#g-028-stage-2-consumed-inference-reuse-2026-10-07)).
  Per-definition linearity and cleanup reuse is also `implemented` and `tested`, with
  complete fresh-check comparisons and actual retained result identities
  ([record](docs/research/compiler-owned-spine-2026-10-02.md#2026-10-07-consumed-per-definition-linearity-results)).
  Editor queries retain source and position indices and prepare isolated candidates on
  the same database after validating the complete public snapshot
  ([implementation and development measurements](benchmarks/scale/RESULTS.md#2026-10-07-consumed-inference-evidence-and-editor-admission)).
  Dependency-validated effects, reachability, determinism and channel-shape results
  retain their actual immutable owners; recursive summaries solve dirty components.
  Inference uses shared composite types while preserving the expanded-type ceiling.
  These mechanisms are `implemented` and `tested` in the
  [spine record](docs/research/compiler-owned-spine-2026-10-02.md).
  Immutable coordinate and binding inputs reuse only after the source/declaration proof
  and retained World identity agree. Namespace reuse likewise requires the same live
  immutable World allocation, while every per-definition version is still checked.
  Initial declaration catalogues additionally require the exact coordinate allocation
  and complete initial constant types; evaluated replacements stay private to a request.
  Per-body projections borrow the current request's bindings only when that live World
  and the exact coordinate allocation match; other requests reconstruct the full mapping.
  Stored inference, linearity, effect, reach and determinism results each capture their
  complete normal-retirement bill before publication. Inspection reads that immutable
  scalar while normal retirement still charges every owned field occurrence, including
  shared and nested results.
  The controlled retention query counts actual owned occurrences from active and spare
  roots, including bodies nested inside determinism results and weak allocation
  anchors, after releasing state locks. Its success, budget refusal, failure,
  cancellation and panic controls are `tested` in the
  [owner observation record](docs/research/compiler-budgets-2026-09-06.md#2026-10-09-semantic-archive-owner-observations);
  shared payloads count per root/path, and caller snapshots are excluded. These ordinary
  observations do not refresh historical soak qualification.
  The [2026-10-10 compiler matrix](benchmarks/scale/RESULTS.md#2026-10-10-current-compiler-matrix)
  meets Tier A on the regular 100K workload at its measured compiler, `0476ae39`.
  It also retains irregular, typed-hole and self-hosting workloads, repeated edits,
  concurrent clients and resident-memory observations. Later callable-query changes
  affect a measured projection path, so current Tier A qualification remains pending;
  those historical timings and memory observations do not qualify the changed path.
  Current Tier B qualification remains due; it gates the Foundation Baseline separately
  in the [program map](ROADMAP.md#program-map).
- **Compiler-question catalogue.** The service and MCP share one catalogue; LSP maps the
  editor operations it supports. One answer differs in precision: catalogued `members`
  returns a list, so a position that is no member access and one whose receiver admits
  nothing both answer empty, while LSP keeps that distinction.

- **Test coverage and deterministic fault matrix.** `wzi test --coverage` reports VM
  instruction and branch outcomes from bytecode sites mapped to source spans, plus the
  compiler-declared failure catalogue and actual cleanup and host outcomes.
  `--fault-matrix` first runs ordinary tests through the production host, then runs a
  fresh simulated baseline, followed, if it succeeds and its replay completes, by one
  injected failure per fallible host occurrence recorded there. It independently replays
  every case under the recorded seed.
  Executed-test text and schema-versioned JSON reports treat incomplete cleanup, origin
  mismatches and bounded matrix refusal as failures; the matrix labels publication
  `unassessed` because the CLI receives no program-specific publication contract. The
  tree-walker combination is explicitly refused. The implementation and CLI boundary are
  `tested`; G-058 still awaits the owner's declaration.

- **Inference transactions and checker ownership.** One transaction owns every
  speculative checker mutation, and probing, patterns, exclusivity, marks, hole fits
  and trait obligations each have one state owner with unit tests; G-021 and G-022 are
  held ([declaration](docs/research/milestone-declarations-2026-09-06.md),
  [record](docs/research/inference-transactions-2026-09-05.md)).

- **Compiler budgets.** Public `*_with_request` library queries take a caller-created
  `CompilerRequest`; a nondefault public profile comes from validated limits. Each
  operation in the six configurable frontends enters its selected work,
  logical storage, diagnostic and answer limits, with source, module, import and target
  admission. Refusal at an
  implemented request boundary returns `compiler-budget-exceeded`, `compiler-cancelled` or
  `compiler-allocation-failed`. The accounting exposed two
  superlinear paths, a parser event insertion and a trait table solved per question,
  and both are repaired. `check`, `fmt`, `fix`, `serve`, `lsp`, and `mcp` accept a
  validated `--compiler-limits` JSON object; omitted fields select `V1`. Other commands
  expose no profile control, and their request-aware stages use `V1`. Older ordinary
  `Result` conveniences also use `V1`; the migrated, formerly infallible convenience
  surface uses an internal unbounded profile and returns `CompilerError` from covered
  fallible allocation paths. The
  [frontend tests](crates/wzi/tests/compiler_limits.rs) exercise refusal through the real
  binary, both MCP eras, retained editor state, and edit publication only after report
  admission. Those migrated ordinary methods share the controlled request-taking
  implementation and preserve typed fallible-allocation errors even when the internal
  profile disables declared limits. Those conveniences expose no caller cancellation
  handle; the request-taking boundary enforces the caller's profile and cancellation.
  The language server honors `$/cancelRequest`
  for the request in flight or one still queued. A property over the generated
  differential corpus pins exact typed refusal one unit of work short of the need,
  deterministic accounting and clean cancellation. The source-bound local Linux memory
  qualification is `pass` under a 1,073,741,824-byte
  `RLIMIT_AS` ceiling. The compiler-budget fuzz target's six tracked seeds each completed
  two deterministic direct replays through construction, normal retirement, answer
  preparation and publication on the frozen source. This focused replay is not the
  seven-target AFL qualification, which passed locally with a 300-second campaign at one
  pinned revision on 2026-09-13, and again as the seven nightly per-target jobs on the
  CI-equivalent Linux runner at `d44141f` on 2026-09-17, saving no crash or hang
  ([fuzzing record](docs/research/fuzzing-matrix-2026-09-10.md)); G-025 is held on that
  evidence ([declaration](docs/research/milestone-declarations-2026-09-22.md)), and no
  hosted runner has executed the matrix. Producer-side
  retirement admission and controlled normal retirement are implemented and tested for
  completed and partially completed `Checked` graphs, including their result shells,
  transferred nested owners, recoverable rejection and terminal publication. A temporary
  request consumer receives `PreparedTemporaryChecked` only after the complete field walk
  is prepaid; REPL compilation likewise keeps its module collection behind a prepaid
  temporary wrapper. REPL-generated source and rejection text is fallibly owned, and each
  result either retires at its request boundary or transfers to the caller. The formatter
  admits every nonempty returned text owner before rendering and admits an unstable-output
  diagnostic's collection shell, slot, diagnostic and message before construction; empty
  whitespace output owns no text retirement. Request-scoped query answers, including
  formatted text, retire their owned fields after response preparation and before
  publication. Active service request-error messages are built through the controlled
  formatter and retire on the same boundary in `serve`, both MCP eras and LSP. CLI request
  owners prepare failures in the selected human, JSON, or SARIF form, retire active
  controlled messages or recoverable load failures, and then seal once; sticky compiler
  stops remain sticky. At the service/query boundary, a recoverable compiler load failure
  normally retires its aggregate, path, and message; a semantic rename rejection normally
  retires its admitted aggregate and message while it is converted to controlled request
  text. A stop on either recoverable path uses prepaid abnormal destruction. Other
  compiler-originated query errors preserve their sticky stop; public convenience results
  transfer to the application. LSP notification failures borrow their active error while
  preparing one controlled message, then retire it and seal once. Temporary LSP reply
  carriers explicitly own hover, location, workspace-change, formatting, completion,
  code-action, hole-fit, diagnostic-publication, and staged-document values until each is
  transferred or retired.
  Focused tests pin field-by-field exact formulas, one-under work and storage, and ordinary
  failure, cancellation and panic. Inputs, phase and check results, session versions and
  final database destruction retire owner by owner through the compiler-owned spine's
  records now that
  [ADR-0143](docs/decisions/0143-the-compiler-owns-its-incremental-state.md)'s migration
  has removed Salsa ([spine record](docs/research/compiler-owned-spine-2026-10-02.md)).
  The local memory result measures its named workloads; the retained-state plateau
  required by G-024 is `tested`, within the scope of one release run on one machine,
  by the [editor-retention soak of 2026-10-03](benchmarks/editor-retention/RESULTS.md)
  ([implementation record](docs/research/compiler-budgets-2026-09-06.md)). The
  ceilings were recalibrated on 2026-09-06 so the [scale measurement](benchmarks/scale/RESULTS.md)
  admits its 1M-line target. The retained pre-reuse measurements show an edit,
  completion or rename re-checking the whole program. The
  [current scale matrix](benchmarks/scale/RESULTS.md#2026-10-10-current-compiler-matrix)
  qualifies the inference reuse above within every Tier A bound. Current Tier B
  qualification remains due for its separate Foundation bounds.

- **Guest-call budget.** G-027 implements validated
  default/explicit profiles, per-task admission, typed host failures, CLI controls,
  profile-bound replay and native continuations. Scoped tests pass, including one fixed
  lawful countdown through 65,536 simultaneous calls on eight backend/profile paths on
  Windows. [The implementation record](docs/research/guest-depth-runtime-2026-09-05.md)
  retains independent reference comparisons, call-transfer controls, and the passing
  combined Windows Rust gate. Feature/MSRV/target checks, fresh CLI corpus and site
  examples, and local package verification also pass.
  G-027 is held on local Windows GNU and Linux gates
  ([declaration](docs/research/milestone-declarations-2026-09-06.md)); hosted platform
  qualification remains open.

## Specified but not implemented

Capability attenuation below the root, package resolution and install-time approval, OS
sandboxing, effect rows in stored function types, `Json` as a derived trait, and the
standard library's outer ring are specified and unbuilt; each sits in its milestone in the
[program map](ROADMAP.md#program-map). Actors and `Shared<T>` are specified and land after
the first public preview
([ADR-0135](docs/decisions/0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md)).
Tagged strings are deferred from active scope. The theory track's T1 through T7 are
`specified`; none is `argued` or `mechanized`.

**Neither foreign boundary is implemented.** CI compiles `wizc` for `wasm32-unknown-unknown`
with warnings denied, which keeps target-specific dead code from accumulating. A compile
target is not a backend: nothing emits or executes Wasm, and nothing generates or checks a
native C-ABI binding
([ADR-0128](docs/decisions/0128-there-are-two-foreign-boundaries.md)).

**Self-hosting does not exist.** `generated/selfhost/` is a compiler-shaped rehearsal
written in Wizzy that runs on both backends. It is preparation, not a compiler that builds
the compiler. The gate it waits on is Gate 1, the Foundation and Bootstrap Baseline
([ADR-0126](docs/decisions/0126-stability-is-earned-in-stages.md),
[ADR-0127](docs/decisions/0127-self-hosting-closes-the-compiler-not-the-runtime.md),
[readiness](docs/launch/readiness.md#gate-1-foundation-and-bootstrap-baseline)), and that
gate is not declared: the owner declares it when every Gate 1 item holds, and no commit
creates it by the passage of time. The memory half of the old one-version rule is closed
now that the deferred-drop path conforms; the rule itself is replaced by the declared
baseline ([readiness audit](docs/research/self-hosting-readiness-2026-09-01.md)).

## Accepted and not yet specified

[ADR-0128](docs/decisions/0128-there-are-two-foreign-boundaries.md) through
[ADR-0136](docs/decisions/0136-six-ergonomic-changes-close-the-syntax-faucet.md) accept
the following with no spec chapter and no code. Each record names the milestone that
specifies and builds it; until then the reserved spellings are landing sites, not syntax.

- Two foreign boundaries: isolated Wasm components and generated, contract-checked native
  C-ABI bindings ([ADR-0128](docs/decisions/0128-there-are-two-foreign-boundaries.md)).
- Host modes and sealed builds: open, audit, and restricted execution on a conventional
  host, and declared build plugins in a sealed sandbox
  ([ADR-0129](docs/decisions/0129-a-conventional-host-runs-open-and-a-build-runs-sealed.md)).
- Supervised fault domains: a bug kills its domain and an explicit supervisor reports it
  ([ADR-0130](docs/decisions/0130-a-bug-kills-a-fault-domain-and-a-supervisor-reports-it.md)).
- Graph domains: owned arenas with typed generational handles for identity-rich structure
  ([ADR-0131](docs/decisions/0131-identity-lives-in-an-owned-graph-domain.md)).
- Transfer: atomic movement of eligible resources and exclusive capabilities between tasks
  ([ADR-0132](docs/decisions/0132-a-resource-may-move-between-tasks-atomically.md)).
- Systems numerics and bytes: fixed-width and `Uint` integers, `Byte`, `Bytes`, bit
  operators, explicit overflow modes, raw IEEE floats
  ([ADR-0134](docs/decisions/0134-systems-numerics-and-bytes-are-ordinary-types.md)).
- Actors and expert shared memory: actors as the ordinary shared service, direct shared
  memory in an expert library, multicore behind the green-task model
  ([ADR-0135](docs/decisions/0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md)).
- The six ergonomic forms: two-phase `inout` calls, optional import aliases, conditional
  pattern binding, labeled enum payloads, struct copy-with-changes, and ordering chains
  ([ADR-0136](docs/decisions/0136-six-ergonomic-changes-close-the-syntax-faucet.md)).

## Known defects and limitations

- **Recovered audit findings are under reconciliation.** The interrupted
  [WZAUDIT suite](evals/leetcode/FINDINGS.md) reported a VM cleanup failure and a
  backend disagreement against its historical build. Their current dispositions and
  candidate validation belong to the
  [audit integration record](docs/research/audit-suite-integration-2026-09-05.md);
  an unfinished audit does not establish a clean correctness claim.
- **Compiler stack acceptance.** Source-dependent compiler traversals use worklists,
  and the CLI and integration harnesses no longer allocate oversized stacks. Complete
  compiler and service cases pass on ordinary Windows and Linux threads, and G-020 is
  held on those local gates ([declaration](docs/research/milestone-declarations-2026-09-06.md)). The hosted
  matrix has never run, and sampled frame-address measurements are observations, not
  total stack bounds ([repair evidence](docs/research/compiler-stack-repair-2026-09-05.md)).
  The [contributor gate](CONTRIBUTING.md#getting-set-up) also checks the measurement
  runner behind `stack-profile`, which plain Clippy does not build.
- Deadlock is a runtime error. The language offers no static liveness guarantee.
- Scheduling is single-threaded and schedule-deterministic. That is a property of this
  scheduler, not a language guarantee, and it is weaker than the schedule independence a
  `deterministic` scope buys.
- The closed scalar v1 contract's handoff plan requires a two-clean-build comparison,
  which remains pending in its
  [source-bound record](docs/research/wizards-os-scalar-handoff-2026-09-10.md). A passing
  measurement would not establish reproducible compiler binaries, package builds, other
  artifacts, or the whole language. Reproducible packages remain M2 work and the
  reproducible self-hosting fixed point remains M4 work in the
  [program map](ROADMAP.md#program-map). Runtime behavior varies through declared host
  effects and through concurrency.
- Everything under [docs/research/](docs/research/) is evidence, not law: dated passes and
  ledgers kept so a conclusion can be traced to what justified it. Accepted ADRs and the
  spec override all of it.

## Performance evidence

The retained record is
[benchmarks/memory/gate-2026-09-02.json](benchmarks/memory/gate-2026-09-02.json), measured
2026-09-02: five samples over seven workloads, all within the project's 1.5× Go gate at
0.226× to 1.284×, with matching checksums, balanced counters, and `tested` native hot
paths. It is bound to a clean commit and tree, on one Windows machine with one CPU and one
toolchain pairing. It is not a general claim that Wizzy is faster than Go, and it says
nothing about variance across machines. Full method and every retained run are in
[benchmarks/memory/RESULTS.md](benchmarks/memory/RESULTS.md).

## Release readiness

All four crate names are reserved on crates.io as version `0.0.0` by `limbwizard`: `wzi`
and `wizc` on 2026-08-29, `wizrt` and `wizrun` on 2026-09-06. These placeholder
reservations are not released toolchains; the
[official wzi record](https://crates.io/api/v1/crates/wzi),
[official wizc record](https://crates.io/api/v1/crates/wizc),
[official wizrt record](https://crates.io/api/v1/crates/wizrt) and
[official wizrun record](https://crates.io/api/v1/crates/wizrun) were checked on
2026-09-06.
There is no supported toolchain release, deployed site or released editor integration.
The private [2026-10-11 progress snapshot](docs/research/progress-release-2026-10-11.md)
retains source and evidence under
[ADR-0160](docs/decisions/0160-private-progress-snapshots-preserve-incubation.md);
its attached manifest records actual publication and qualification. It establishes no
compatibility baseline. Public publication waits on
[Gate 2, the public preview](docs/launch/readiness.md#gate-2-public-preview), which comes
after Gate 1 (the Foundation and Bootstrap Baseline) and after the v0.4 self-hosting fixed
point; every Gate 2 blocker passes at one immutable candidate SHA before public distribution. The claim-by-claim position for public copy is
[docs/launch/claims.md](docs/launch/claims.md).

## Keeping this page true

This is the one place that states current status; the roadmap states sequence and gates.
The status block between the `status:start` and `status:end` markers is copied byte for
byte into [README.md](README.md) and staged into the site, so the block, its copy, and the
site change in one commit, and `crates/wizc/tests/thesis.rs` binds the copies to this
page. Any change that marks a milestone or gate held updates this page, the matching
claims-matrix rows, and the readiness boxes in the same change. Tests pin evidence links
and forbidden status wording, but a human claim review is still required at every
candidate SHA.
