# Wizzy status

This page records implemented behavior, limitations, and evidence for the current tree.
[ROADMAP.md](ROADMAP.md) owns planned work and sequence; the accepted
[decisions](docs/decisions/) and [specification](docs/spec/) govern both.

<!-- status:start -->
Wizzy is **experimental, pre-0.1, source-only, and not for production use.** The workspace version is `0.0.1`, the repository is private, and there are no released toolchain artifacts or published site.

| Fact | State | Evidence |
| --- | --- | --- |
| Program milestone | M0 (reconciling the accepted decisions, the spec and the roadmap) held on 2026-09-06 ([declaration](docs/declarations/m0.md)); M1 (compiler repairs and the last language surface before the Foundation Baseline) held on 2026-10-29 at `80cf76c`, declared under [ADR-0167](docs/decisions/0167-the-integrator-declares-m1-rows-as-release-delegate.md) ([declaration](docs/declarations/m1.md)), with the later stages of four continuing roadmap rows (G-029, G-092, G-110 and G-120) still open; no later milestone is declared held | [ROADMAP.md](ROADMAP.md#program-map) |
| Root capability | A permitted launch hands `fn main(caps: Caps)` an unforgeable root; nothing narrows it below the entry and no standard-library operation takes one, so authority below the entry is still ambient | [ADR-0123](docs/decisions/0123-a-root-grant-is-what-was-checked-and-permitted.md) |
| Self-hosting | Does not exist; `generated/selfhost/` is a rehearsal that runs on both backends, not a compiler that builds the compiler | [rehearsal and checks](generated/README.md#the-self-hosting-rehearsal) |
| Packages | Not built: no resolver, lockfile, registry, or build plugins, and no manifest; `wzi new` writes none because nothing would read one | [ROADMAP.md](ROADMAP.md#m2-authority-package-and-interop-vertical-slice) |
| WebAssembly and native | Neither foreign boundary exists; CI type-checks `wizc` for `wasm32` with `cargo clippy` and generates no code, and the native C-ABI boundary is accepted but unbuilt | [ADR-0128](docs/decisions/0128-there-are-two-foreign-boundaries.md) |
| Multicore | One host thread; the scheduler is single-threaded and reproducible under controlled inputs, which is a property of this scheduler, not a language guarantee | [ADR-0135](docs/decisions/0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md) |
| Graph domains | Accepted and unbuilt; the ordinary heap stays acyclic and there is no cycle collector | [ADR-0131](docs/decisions/0131-identity-lives-in-an-owned-graph-domain.md) |
| Proofs | T1 through T7 are `specified`; none is `argued` or `mechanized` | [formal design](docs/design/formal.md) |
| Release | Private [progress snapshots](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/progress-release-2026-10-11.md) distribute source and evidence only; no supported toolchain release or deployed site; `wzi`, `wizc`, `wizrt`, and `wizrun` have `0.0.0` name reservations | [registry status](STATUS.md#release-readiness) and [launch readiness](docs/launch/readiness.md#gate-2-public-preview) |
<!-- status:end -->

Versions name gates, not maturity. Gate versions start at `v0.3`, which M0 to M3 all belong
to; `v0.1` and `v0.2` are only the names of earlier language surfaces and their example
corpora, so this tree runs those surfaces while the toolchain is pre-0.1. A crate version, when
one is spent, names the completed gate it corresponds to ([tooling](docs/design/tooling.md)),
and none has been spent. M0 and M1 are
milestones in the [program map](ROADMAP.md#program-map), a G-number is one row of its tables,
and a row or milestone is held when its acceptance has been declared met.

## Implemented and tested

| Area | What holds | Where it stops |
| --- | --- | --- |
| Core language | The v0.1 and v0.2 surfaces and the six M1 forms (`if let` and `while let`, ordering chains, optional import aliases, two-phase `inout`, labeled payloads, struct updates) run, format and check | An experimental implementation, not a stability promise; under G-055 no further syntax enters before the Foundation Baseline without a superseding owner decision and an accepted program |
| Numerics and bytes | `Int8` to `Uint128` with exact contextual literals, the bit operators, raw `Float32` and `Float64`, and `Bytes` with copy-on-write slices, endian access, checked UTF-8 and byte file I/O, on the tree walker, VM and native tier | 128-bit arithmetic, raw `%` and byte operations run through attributed VM fallback inside native code; portable bytecode v1 refuses the domains; no network byte I/O exists |
| Tree walker | The reference interpreter | Shared non-concurrent subset only; it refuses concurrency explicitly |
| Bytecode VM | The default runner for `run` and `test` | Where structured concurrency lives |
| Independent semantic checks | Mathematical integer expectations and bounded Core references cover calls, control, snapshot captures, owner delivery, cleanup and suspension. Structural, initialization, ownership and borrow validation surrounds ownership optimization. Pointwise primitive facts check typed operands, annotations, returns and ordered call seating. Debug source, memory-rewrite and native preparation/join inspections and a finite complete-native arithmetic/control domain are implemented and tested | [Selected conformance and sensitivity evidence](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/semantic-oracles-2026-09-05.md) and [pass contracts](docs/design/compiler-architecture.md#pass-contracts); unknown projected and producer-classified representations remain a trust boundary. The references admit named finite subsets; suspension observations certify a bounded protocol, and translation checks do not prove arbitrary native code. Every oracle test passed in the merge tier at `80cf76c`, on which G-023 is held ([declaration](docs/declarations/m1.md)) |
| Interfaces | Explicit `interface` and `conform` declarations, coherent conditional conformance, UFCS requirements and authority ceilings; the eight interface acceptance programs run on the applicable backends; `try` converts a differing error through its one `ConvertsTo` conformance on the `Err` path | [Implementation and tests](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/explicit-interfaces-2026-10-02.md); G-046 is held at `80cf76c` ([declaration](docs/declarations/m1.md)). Every one of the eight enters native code with VM fallback; none runs wholly native |
| Effects | Rank-1 inference across the call graph; `uses` checked both ways; stored and returned function types carry effect rows ordered by inclusion, and a value is held to the row it flows into | By-value and `read` parameter callbacks stay capture-polymorphic; an `inout` function slot has a fixed row; `wzi fix` does not write rows |
| Authority | Compiler-computed report; whole-program `--allow` and `--deny-all` narrowing at launch, for `run`, `test` and `repl`; the root `Caps` it authorizes handed to `fn main(caps: Caps)` | Attenuation, scoped grants, capability-taking primitives, and package approval are M2 work |
| Resources | Structural linearity, one unwind, derived reverse-order cleanup; every deferred-drop drain keeps the per-turn bound, teardown included, through synthetic teardown turns | No standard-library resource handles; some data positions stay forbidden |
| Concurrency | Green tasks, scopes, channels, cancellation, deterministic simulation; `Transfer` is derived structurally, a resource moves between tasks with one owner and one close at every handoff, crossings are counted as move, copy or promote, a scope closes its children's leftover results in its own task at exit, children still blocked when their owner finishes unwinding under a deadlock pass with their results to the scope above, and no task handle outlives its scope | One host thread; no shared mutable state; VM only; a copy at a crossing is copy-on-write sharing in this runtime; a channel left holding an effectful payload inside `scope deterministic` is refused |
| Collections | Insertion-ordered maps and sets over one tombstoned representation; deque drains, `insert_if_absent`, the `Iterator` interface and the aggregate helpers the graded catalogue needed | Maps never reach the native tier by design; `for` does not consume an iterator |
| Serialization | Derived JSON over an ordinary `std.json` loaded from the embedded standard-source registry: one encoding per type, exact integers, byte arrays, labeled variants, external names and path-aware errors | A type has an encoding only when its module imports `std.json`; map values and reused generic values need `Copy` |
| Compiler queries | Typed holes, `expectedType`, `allowedEffects`, `contextFor` with authority, ownership, cleanup and suspension facts, and `prefixTypability` with witnesses, through `serve`, MCP and the LSP | A diagnostic-free published program can supply a one-check prefix witness; fallback search may use up to three checks. Paired 10K and 100K latency qualified at `80cf76c` on one machine, the laptop reference machine [ADR-0171](docs/decisions/0171-quiet-host-measurements-run-on-the-laptop-runner.md) names ([scale results](benchmarks/scale/RESULTS.md#candidate-80cf76c-on-the-laptop-reference-machine)) |
| Tooling | Every command in the [CLI reference](site/src/content/docs/reference/cli.md); `wzi --help` at the same revision is the fact | No released editor integration |
| Editor publication | Prepared updates publish all affected programs and authoritative buffers together; dropped candidates preserve the published revision | [Verified input reuse and rollback](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/editor-publication-2026-09-05.md); configurable editor and query operations enter [declared compiler limits](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/compiler-budgets-2026-09-06.md). Completed and partially completed checker results have tested producer-side cleanup admission. Request-scoped query answers, active request-error messages, recoverable load failures, and semantic rename rejections use controlled normal retirement at their publication or conversion boundary. The language server cancels withdrawn requests and bounds queued frames and bytes without blocking cancellation. Shared services admit aggregate program, module, text and buffer state before publication; LSP file authorities are local-only. The [historical soak](benchmarks/editor-retention/RESULTS.md) covers twelve input, trait and arena dimensions at its named revision. The current ordinary gate covers twenty-six semantic and thirty-eight ordinary owner dimensions, including one retirement-bill scalar per owned inference, linearity, effect, reach and determinism result, with flat byte and owner floors across seven workloads; the [retention soak](benchmarks/editor-retention/RESULTS.md#soak-at-80cf76c) and the nightly compiler-memory job qualify them at `80cf76c`, within one release run on one machine, the laptop runner |
| Portable bytecode | A verified, budgeted scalar v1 contract and detached runner; the [Wizard's OS scalar procedure](docs/os-userland.md#scalar-compiler-handoff) is prepared for source-bound qualification at one pinned reachable revision | The remote two-clean-build comparison, Wizard's OS adapter, target ABI result, full-language compatibility, OS gate, G-082, and Foundation Gate 1 remain open |

CI defines accepted-example checks for Linux, macOS and Windows, with an additional
Linux CLI check and a nightly differential/rehearsal soak. Ordinary Linux jobs and the
site build select the laptop runner; Windows, macOS and coverage select GitHub-hosted
runners and start only on a public repository, and the nightly jobs run on request. The laptop has passed an Actions prerequisite check for
Python 3.13.7, TLS, SQLite, temporary virtual environments and retained artifact delivery;
`80cf76c` was pushed together with its declaration commit, so no Actions run is bound to it. At
`076dd04`, two commits later, the ordinary Linux compiler jobs of the CI run and the site build
passed on the laptop, and its Windows, macOS and coverage jobs ended with no step run. The
[declaration's gate](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/milestone-declarations-2026-10-29.md#the-gate)
passes at `80cf76c`: the merge tier on Windows 11, and the laptop Linux runner's compiler-memory,
AddressSanitizer, soak, coverage, fuzz and Miri jobs, which `scripts/nightly.py` runs unattended
outside Actions; those manifests, not the hosted scheduled jobs, are the nightly evidence. The [earlier local gate](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/milestone-declarations-2026-09-06.md#the-gate)
passed on Windows GNU and on Linux under WSL; macOS has never been exercised. Inspected
hosted jobs were refused before any step ran because of account payment/spending
restrictions; hosted platform qualification remains open.

## Implemented but experimental or incomplete

M1 and every M1 row except the four that continue past it are held at `80cf76c`
([declaration](docs/declarations/m1.md)); each entry below states where
its behavior stops. WZA numbers name findings of the
[audit suite](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/evals/leetcode/FINDINGS.md), which runs a catalogue of algorithm tasks through the
compiler. Implemented and passing the merge tier at `80cf76c`: the `read` parameter mode and its
cleanup/default argument checks, the WZA-010 indexed and keyed place repair, the WZA-014
tree-walker replacement transfer, recovery for malformed interpolation and rejected nested
function declarations (WZA-005, WZA-006), G-055's refusal diagnostics, the approved
`List.any` helper, and the Miri fixture-embedding repair. The
[audit qualification](evals/leetcode/qualification.json) was rebuilt at `80cf76c`: all ten
comparison families and the full catalogue ran again, and 130 of 150 tasks are qualified.
WZA-011 is repaired: a direct call whose type arguments are all `Copy` runs
the callee's Copy plan, so a shared list passes and slices there without a copy; the
calls that still run the general plan are the [cost model's](docs/design/memory.md#cost-model),
and `wzi explain-memory` names each with its reason. That residual disagrees with spec/03's O(1)
slice law and is recorded for the owner. Catalogue task LC271 is a premium LeetCode problem; it passes and stays
unqualified in the requalification at `80cf76c`. G-029, G-092, G-110 and G-120 keep their
later delivery stages open. G-030's acceptance is the study's executable answer keys; the six-reader
study is G-136, a Gate 2 item ([ADR-0166](docs/decisions/0166-the-reader-study-gates-the-public-preview.md)), and no predictability result is claimed
until it holds.

- **Native tier.** Cranelift lowering executes hot regions and is covered by
  VM/native differential tests, but there is no user-facing native-output command.
- **Query spine routing.** The CLI and the shared service run on the compiler-owned query
  spine ([ADR-0143](docs/decisions/0143-the-compiler-owns-its-incremental-state.md)): the
  inputs, the phase and whole-program results and a session's versions are records in
  generational arenas under roots, and Salsa is no longer a dependency. Dependency-validated
  reuse of constant, function, test, linearity, cleanup, effect, reachability, determinism
  and channel-shape results is `implemented` and `tested`, with fresh-check comparisons and
  retained result identities ([spine record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/compiler-owned-spine-2026-10-02.md));
  editor queries retain source and position indices and prepare isolated candidates after
  validating the public snapshot
  ([measurements](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/benchmarks/scale/RESULTS.md#2026-10-07-consumed-inference-evidence-and-editor-admission)).
  The controlled retention query and its success, budget refusal, failure, cancellation
  and panic controls are `tested`
  ([owner observation record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/compiler-budgets-2026-09-06.md#2026-10-09-semantic-archive-owner-observations));
  those ordinary observations do not refresh historical soak qualification. The
  [2026-10-10 compiler matrix](benchmarks/scale/RESULTS.md#2026-10-10-current-compiler-matrix)
  meets Tier A on the regular 100K workload at `0476ae39` on the owner's desktop, and the
  laptop, the reference machine since
  [ADR-0171](docs/decisions/0171-quiet-host-measurements-run-on-the-laptop-runner.md),
  meets it at `80cf76c` under [ADR-0172](docs/decisions/0172-tier-a-cold-open-on-the-laptop-is-scaled-by-the-measured-ratio.md)'s 7.41 s cold-open bound ([scale results](benchmarks/scale/RESULTS.md#candidate-80cf76c-on-the-laptop-reference-machine));
  Tier B remains due for the Foundation Baseline ([program map](ROADMAP.md#program-map)).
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
  `tested`, and G-058 is held at `80cf76c` ([declaration](docs/declarations/m1.md)).

- **Inference transactions and checker ownership.** One transaction owns every
  speculative checker mutation, and probing, patterns, exclusivity, marks, hole fits
  and trait obligations each have one state owner with unit tests; G-021 and G-022 are
  held ([declaration](docs/declarations/m0.md),
  [record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/inference-transactions-2026-09-05.md)).

- **Compiler budgets.** Public `*_with_request` queries take a caller-created
  `CompilerRequest`; every operation in the six configurable frontends enters its work,
  storage, diagnostic and answer limits, and refusal returns `compiler-budget-exceeded`,
  `compiler-cancelled` or `compiler-allocation-failed`. `check`, `fmt`, `fix`, `serve`,
  `lsp` and `mcp` accept a validated `--compiler-limits` object, other commands use `V1`,
  and the migrated convenience surface uses an internal unbounded profile while still
  returning typed allocation failures ([frontend tests](crates/wzi/tests/compiler_limits.rs)).
  The two superlinear paths the accounting exposed are repaired, the language server
  honors `$/cancelRequest`, and a property over the generated corpus pins exact typed
  refusal one unit of work short of the need, deterministic accounting and clean
  cancellation. Producer-side retirement admission and controlled normal retirement are
  `implemented` and `tested` for checker results, REPL compilation, the formatter,
  request-scoped answers, CLI failure output and every LSP reply carrier, and inputs,
  phase results, session versions and database destruction retire owner by owner through
  the spine's records ([implementation record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/compiler-budgets-2026-09-06.md),
  [spine record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/compiler-owned-spine-2026-10-02.md)). The source-bound
  Linux memory qualification is `pass` under a 1,073,741,824-byte `RLIMIT_AS` ceiling, most
  recently on the laptop runner at `80cf76c`, and
  the compiler-budget fuzz target belongs to the seven-target matrix on which G-025 is
  held ([fuzzing record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/fuzzing-matrix-2026-09-10.md),
  [declaration](docs/declarations/m1.md)); no hosted runner has
  executed it. The retained-state plateau G-024 requires is `tested`, within one release
  run on one machine, by the
  [editor-retention soak at `80cf76c`](benchmarks/editor-retention/RESULTS.md#soak-at-80cf76c)
  on the laptop runner, and the laptop's scale matrix qualifies inference reuse within every
  Tier A bound at the same revision ([scale results](benchmarks/scale/RESULTS.md#candidate-80cf76c-on-the-laptop-reference-machine)). G-024 is
  held on that evidence ([declaration](docs/declarations/m1.md));
  Tier B qualification remains due for its separate Foundation bounds.

- **Guest-call budget.** G-027 implements validated
  default/explicit profiles, per-task admission, typed host failures, CLI controls,
  profile-bound replay and native continuations. Scoped tests pass, including one fixed
  lawful countdown through 65,536 simultaneous calls on eight backend/profile paths on
  Windows. [The implementation record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/guest-depth-runtime-2026-09-05.md)
  retains independent reference comparisons, call-transfer controls, and the passing
  combined Windows Rust gate. Feature/MSRV/target checks, fresh CLI corpus and site
  examples, and local package verification also pass.
  G-027 is held on local Windows GNU and Linux gates
  ([declaration](docs/declarations/m0.md)); hosted platform
  qualification remains open.

## Specified but not implemented

Capability attenuation below the root, package resolution and install-time approval, OS
sandboxing, and the standard library's outer ring are specified and unbuilt; each sits in
its milestone in the [program map](ROADMAP.md#program-map). Actors and `Shared<T>` are accepted but
have no spec chapter yet, and they land at M6, after the first public preview
([ADR-0135](docs/decisions/0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md)); see
[Accepted and not yet specified](#accepted-and-not-yet-specified).
Tagged strings are deferred from active scope. The theory track's T1 through T7 are
`specified`; none is `argued` or `mechanized`.

**Neither foreign boundary is implemented.** CI type-checks `wizc` for
`wasm32-unknown-unknown` with `cargo clippy` and warnings denied, which keeps target-specific
dead code from accumulating and generates no code. A type-check is not a backend: nothing emits or executes Wasm, and nothing generates or checks a
native C-ABI binding
([ADR-0128](docs/decisions/0128-there-are-two-foreign-boundaries.md)).

**Self-hosting does not exist.** `generated/selfhost/` is a compiler-shaped rehearsal
written in Wizzy that runs on both backends. It is preparation, not a compiler that builds
the compiler. The gate it waits on is Gate 1, the Foundation and Bootstrap Baseline
([ADR-0126](docs/decisions/0126-stability-is-earned-in-stages.md),
[ADR-0127](docs/decisions/0127-self-hosting-closes-the-compiler-not-the-runtime.md),
[readiness](docs/launch/readiness.md#gate-1-foundation-and-bootstrap-baseline)), and that
gate is not declared: the owner declares it when every Gate 1 item holds, and no commit
creates it by the passage of time. ADR-0126 replaced the old one-version interval with
this declared baseline.

## Accepted and not yet specified

[ADR-0128](docs/decisions/0128-there-are-two-foreign-boundaries.md) through
[ADR-0131](docs/decisions/0131-identity-lives-in-an-owned-graph-domain.md) and
[ADR-0135](docs/decisions/0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md)
accept the following with no spec chapter and no code. Each record names the milestone
that specifies and builds it; until then the reserved spellings are landing sites, not
syntax. The remaining M0 records, `Transfer`, systems numerics and bytes, and the six
ergonomic forms, are implemented and listed above.

- Two foreign boundaries: isolated Wasm components and generated, contract-checked native
  C-ABI bindings ([ADR-0128](docs/decisions/0128-there-are-two-foreign-boundaries.md)).
- Host modes and sealed builds: open, audit, and restricted execution on a conventional
  host, and declared build plugins in a sealed sandbox
  ([ADR-0129](docs/decisions/0129-a-conventional-host-runs-open-and-a-build-runs-sealed.md)).
- Supervised fault domains: a bug kills its domain and an explicit supervisor reports it
  ([ADR-0130](docs/decisions/0130-a-bug-kills-a-fault-domain-and-a-supervisor-reports-it.md)).
- Graph domains: owned arenas with typed generational handles for identity-rich structure
  ([ADR-0131](docs/decisions/0131-identity-lives-in-an-owned-graph-domain.md)).
- Actors and expert shared memory: actors as the ordinary shared service, direct shared
  memory in an expert library, multicore behind the green-task model
  ([ADR-0135](docs/decisions/0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md)).

## Known defects and limitations

- **Recovered audit findings are under reconciliation.** The interrupted
  [WZAUDIT suite](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/evals/leetcode/FINDINGS.md) reported a VM cleanup failure and a
  backend disagreement against its historical build. Their current dispositions and
  candidate validation belong to the
  [audit integration record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/audit-suite-integration-2026-09-05.md);
  an unfinished audit does not establish a clean correctness claim.
- **Compiler stack acceptance.** Source-dependent compiler traversals use worklists,
  and the CLI and integration harnesses no longer allocate oversized stacks. Complete
  compiler and service cases pass on ordinary Windows and Linux threads, and G-020 is
  held on those local gates ([declaration](docs/declarations/m0.md)). The hosted
  matrix has never run, and sampled frame-address measurements are observations, not
  total stack bounds ([repair evidence](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/compiler-stack-repair-2026-09-05.md)).
  The [merge tier](CONTRIBUTING.md#checks-run-in-tiers) also checks the measurement
  runner behind `stack-profile`, which plain Clippy does not build.
- Deadlock is a runtime error. The language offers no static liveness guarantee.
- A running program has no memory budget. The guest call-depth budget stops explicit
  recursion near its 65,536 default, but implicit cleanup is exempt and depth bounds neither
  total live frames, task creation, memory nor steps
  ([spec 07](docs/spec/07-errors.md#guest-call-depth-budget)), so a `close` that creates a
  resource in its own cleanup grows memory until the host aborts the process. A memory budget
  is future work, not an M1 repair.
- Scheduling is single-threaded and reproducible under controlled inputs. That is a property of this
  scheduler, not a language guarantee, and it is weaker than the schedule independence a
  `deterministic` scope buys.
- The closed scalar v1 contract's [qualification procedure](docs/os-userland.md#scalar-compiler-handoff)
  requires a source-bound two-clean-build comparison, which remains pending. A passing
  measurement would not establish reproducible compiler binaries, package builds, other
  artifacts, or the whole language. Reproducible packages remain M2 work and the
  reproducible self-hosting fixed point remains M4 work in the
  [program map](ROADMAP.md#program-map). Runtime behavior varies through declared host
  effects and through concurrency.
- Everything under [docs/research/](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/README.md) is evidence, not law: dated passes and
  ledgers kept so a conclusion can be traced to what justified it. Accepted ADRs and the
  spec override all of it.

## Performance evidence

One retained record is
[benchmarks/memory/gate-2026-09-02.json](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/benchmarks/memory/gate-2026-09-02.json), measured
2026-09-02: five samples over seven workloads, all within the project's 1.5× Go gate at
0.226× to 1.284×, with matching checksums, balanced counters, and `tested` native hot
paths. It is bound to clean commit `12e1564` and its tree, on one Windows machine (Intel Core
i7-13700KF) with `rustc 1.97.1` and Go 1.27.0. It is not a general claim that Wizzy is faster than Go, and it says
nothing about variance across machines. The same machine missed the gate on four rows on
2026-09-23 at `b3a2f79` (`alloc_churn`, `cow_unique`, `green_fanout` and `frame_reuse`) and held all seven
again on 2026-09-27 and on 2026-09-28, the last at `bd730d6`. At `80cf76c` the gate was measured twice on the
laptop reference machine
[ADR-0171](docs/decisions/0171-quiet-host-measurements-run-on-the-laptop-runner.md) names
(Intel Core i7-10510U, `rustc 1.97.1`, Go 1.27.0), five samples each time,
and it is not held there: `cow_unique` and `green_fanout` exceed 1.5 times Go in both
samples ([results](benchmarks/memory/RESULTS.md#candidate-80cf76c-on-the-laptop-reference-machine)).
No M1 row or stage takes the gate as acceptance. Full method and every retained run are in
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
The private [2026-10-11 progress snapshot](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/progress-release-2026-10-11.md)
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
