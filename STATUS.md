# Wizzy status

This page records implemented behavior, limitations, and evidence for the current tree.
[ROADMAP.md](ROADMAP.md) owns planned work and sequence; the accepted
[decisions](docs/decisions/) and [specification](docs/spec/) govern both.

<!-- status:start -->
Wizzy is **experimental, source-only, and not for production use.** The workspace version is `0.3.0` (the Foundation Baseline candidate), the repository is private, and there are no released toolchain artifacts or published site.

| Fact | State | Evidence |
| --- | --- | --- |
| Program milestone | M0 (reconciling the accepted decisions, the spec and the roadmap) held at `57a1d77` ([declaration](docs/declarations/m0.md)); M1 (compiler repairs and the last language surface before the Foundation Baseline) held at `80cf76c`, declared under [ADR-0167](docs/decisions/0167-the-integrator-declares-m1-rows-as-release-delegate.md) ([declaration](docs/declarations/m1.md)), with the later stages of four continuing roadmap rows (G-029, G-092, G-110 and G-120) still open; M2 (authority, packages and interop) held at `6af4707` on the Linux reference host, declared under [ADR-0200](docs/decisions/0200-the-integrator-declares-m2-on-what-a-tier-runs.md) ([declaration](docs/declarations/m2.md)), with its Windows and macOS clauses moved to G-139; no later milestone is declared held | [ROADMAP.md](ROADMAP.md#program-map) |
| Root capability | A permitted launch hands `fn main(caps: Caps)` an unforgeable root, and `std.fs`, `std.env`, `std.time`, `std.random`, `std.io`, `std.process`, `std.net` and `std.secrets` narrow it into capability values that their operations take; the ambient forms of those operations remain, so a program that takes no `Caps` is still ambient, and only a dependency's public functions are refused ambient authority | [ADR-0184](docs/decisions/0184-a-capability-is-a-value-its-minting-module-narrows.md) |
| Self-hosting | Does not exist. The Wizzy compiler in `compiler/` has its lexer, parser and formatter, whose tokens, lossless syntax tree, syntax diagnostics and canonical text equal stage 0's on every corpus input; nothing after the formatter yet | [compiler architecture](docs/design/compiler-architecture.md#stage-0-and-self-hosting) |
| Packages | Held on Linux with M2: `wzi.toml`, minimal-version resolution, `wzi.lock`, a directory registry with signed provenance, the install diff with `allow`, `warn` and `deny` policy, and build plugins whose Wizzy code runs in a declared sandbox while the tools they start run with host authority; the registry is a local directory, nothing fetches over a network, and no Windows or macOS run exists | [chapter 14](docs/spec/14-packages.md) |
| WebAssembly and native | A Wizzy program instantiates Wasm components and calls native C-ABI libraries through declared bindings, on the VM and on Linux only, held with M2; nothing emits Wasm from Wizzy (CI type-checks `wizc` for `wasm32` with `cargo clippy` and generates no code), a native aggregate by value is refused, and opaque native code is full-authority-equivalent: a restricted launch runs a native binding of either class only under `--allow native:<module>.<binding>` | [chapter 15](docs/spec/15-foreign-boundaries.md) |
| Multicore | One host thread; the scheduler is single-threaded and reproducible under controlled inputs, which is a property of this scheduler, not a language guarantee | [ADR-0135](docs/decisions/0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md) |
| Graph domains | Designed and unbuilt: ADR-0206 fixes the handles, the method surface and the laws, and G-096 builds them at M6; the ordinary heap stays acyclic and there is no cycle collector | [ADR-0131](docs/decisions/0131-identity-lives-in-an-owned-graph-domain.md), [ADR-0206](docs/decisions/0206-a-graph-domain-is-a-tagged-value-whose-handles-are-checked-positions.md) |
| Proofs | T2 authority soundness, T8 capability safety and T9 manifest soundness (law 1) and T3 and T4 value semantics and exclusivity (law 2) are `argued` on paper in [the argued cases](docs/formal/arguments.md), with the M3 audit's repairs made; T10 and T11 transfer and cleanup (law 3) are `argued` on paper there; T1 type soundness, T5 data-race freedom, T6 production preemption and T7 scope and termination quiescence are `specified`, and simulation adequacy, the sixth law, has no stated proposition; none is `mechanized` | [formal design](docs/design/formal.md) |
| Release | Private [progress snapshots](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/progress-release-2026-10-11.md) distribute source and evidence only; no supported toolchain release or deployed site; `wzi`, `wizc`, `wizrt`, and `wizrun` have `0.0.0` name reservations | [registry status](STATUS.md#release-readiness) and [launch readiness](docs/launch/readiness.md#gate-2-public-preview) |
<!-- status:end -->

Versions name gates, not maturity. Gate versions start at `v0.3`, which M0 to M3 all belong
to; `v0.1` and `v0.2` are only the names of earlier language surfaces and their example
corpora, so this tree runs those surfaces under the toolchain at `0.3.0`. A crate version names the
gate it corresponds to ([tooling](docs/design/tooling.md)); `0.3.0` is the Foundation Baseline
candidate and nothing is published at it. M0 and M1 are
milestones in the [program map](ROADMAP.md#program-map), as is M2, a G-number is one row of its tables,
and a row or milestone is held when its record states its acceptance met at one revision. M0 to M2
were declared by the owner or a release delegate; from M3 on the integrator holds them
([ADR-0218](docs/decisions/0218-the-integrator-holds-a-milestone-on-retained-evidence-and-fresh-agents-stand-in-for-outside-readers.md)).

## Implemented and tested

| Area | What holds | Where it stops |
| --- | --- | --- |
| Core language | The v0.1 and v0.2 surfaces and the six M1 forms (`if let` and `while let`, ordering chains, optional import aliases, two-phase `inout`, labeled payloads, struct updates) run, format and check | An experimental implementation, not a stability promise; under G-055 no further syntax enters before the Foundation Baseline without a superseding owner decision and an accepted program |
| Numerics and bytes | `Int8` to `Uint128` with exact contextual literals, the bit operators, raw `Float32` and `Float64`, and `Bytes` with copy-on-write slices, endian access, checked UTF-8 and byte file I/O, on the VM, the native tier and the test-only tree walker | 128-bit arithmetic, raw `%` and byte operations run through attributed VM fallback inside native code; portable bytecode v1 refuses the domains |
| Bytecode VM | The engine behind `wzi run`, `wzi test` and the REPL | Where structured concurrency lives; a program runs at VM speed, since no command reaches native code ([ADR-0180](docs/decisions/0180-two-engines-with-separate-jobs.md)) |
| Tree walker | A test-only reference, in-process; no command reaches it | Shared non-concurrent subset only; it refuses concurrency explicitly, and it goes once an independent Core reference covers what it checks |
| Independent semantic checks | Mathematical integer expectations check integer arithmetic; the bounded Core references that covered calls, control, snapshot captures, owner delivery, cleanup and suspension are no longer in the tree. Structural, initialization, ownership and borrow validation surrounds ownership optimization. Pointwise primitive facts check typed operands, annotations, returns and ordered call seating. Debug source, memory-rewrite and native preparation/join inspections and a finite complete-native arithmetic/control domain are implemented and tested | [Selected conformance and sensitivity evidence](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/semantic-oracles-2026-09-05.md) and [pass contracts](docs/design/compiler-architecture.md#pass-contracts); unknown projected and producer-classified representations remain a trust boundary. The references admit named finite subsets; suspension observations certify a bounded protocol, and translation checks do not prove arbitrary native code. Every oracle test passed in the merge tier at `80cf76c`, on which G-023 is held ([declaration](docs/declarations/m1.md)); since the test cut of 2026-11-14 the independent checks are the narrower set [ADR-0213](docs/decisions/0213-ten-corrections-close-the-m3-records-audit.md) names: the WIR-M verifier on every compiled program, the corpus on both engines, the generated differential and metamorphic samples, and the `backend_differential` fuzz target. Since 2026-11-21 the reference oracle in `crates/wizcore` runs Core's sequential and cleanup rules, and the corpus requires the VM's output from every program inside its coverage, 23 of the 265 corpus `run` programs at its first stage ([ADR-0224](docs/decisions/0224-a-core-machine-is-the-oracle-the-engines-are-checked-against.md)) |
| Interfaces | Explicit `interface` and `conform` declarations, coherent conditional conformance, UFCS requirements and authority ceilings; the eight interface acceptance programs run on the applicable backends; `try` converts a differing error through its one `ConvertsTo` conformance on the `Err` path | [Implementation and tests](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/explicit-interfaces-2026-10-02.md); G-046 is held at `80cf76c` ([declaration](docs/declarations/m1.md)). Every one of the eight enters native code with VM fallback; none runs wholly native |
| Effects | Rank-1 inference across the call graph; `uses` checked both ways; stored and returned function types carry effect rows ordered by inclusion, and a value is held to the row it flows into | By-value and `read` parameter callbacks stay capture-polymorphic; an `inout` function slot has a fixed row; `wzi fix` does not write rows |
| Authority | Compiler-computed report; whole-program `--allow` and `--deny-all` narrowing at launch, for `run`, `test` and `repl`; the root `Caps` it authorizes handed to `fn main(caps: Caps)` | Capability values narrow the root for the filesystem, environment, clocks, randomness, the console, processes, the network and secrets; scoped `--allow effect:target` grants are enforced and `--audit` writes a run report. A restricted launch refuses a program that reaches a `trusted-native` or `opaque-native` binding, directly or through a constant or default argument, unless `--allow native:<module>.<binding>` names it, and refuses a `native:` grant that names no binding it reaches ([ADR-0208](docs/decisions/0208-two-corrections-close-the-claims-audit.md), [ADR-0212](docs/decisions/0212-a-restricted-launch-names-every-native-binding-it-runs.md)). A child process runs with host authority and there is no OS sandbox; held with M2 at `6af4707` ([declaration](docs/declarations/m2.md)) |
| Resources | Structural linearity, one unwind, derived reverse-order cleanup; every deferred-drop drain keeps the per-turn bound, teardown included, through synthetic teardown turns, which is `implemented`, since no test has read the drain counters since the test cut of 2026-11-14 | `fs.File`, `process.Child`, `process.Pipe`, `net.Listener` and `net.Socket` are the standard-library resource handles; some data positions stay forbidden |
| Concurrency | Green tasks, scopes, channels, cancellation, deterministic simulation; `Transfer` is derived structurally, a resource moves between tasks with one owner and one close at every handoff (`argued` as T10 and T11 in [docs/formal/arguments.md](docs/formal/arguments.md), `tested` by `crates/wizc/tests/programs/laws/`), crossings are counted as move, copy or promote, a scope closes its children's leftover results in its own task at exit, a channel closes its queued resources where the binding or parameter holding its last handle is released at the end of its block ([ADR-0209](docs/decisions/0209-observable-cleanup-is-lexical.md); a temporary handle passed by value is the callee's parameter and goes when the callee returns), children still blocked when their owner finishes unwinding under a deadlock pass with their results to the scope above, and no task handle outlives its scope | One host thread; no shared mutable state; VM only; a copy at a crossing is copy-on-write sharing in this runtime |
| Collections | Insertion-ordered maps and sets over one tombstoned representation; deque drains, `insert_if_absent`, the `Iterator` interface and the aggregate helpers the graded catalogue needed | Maps never reach the native tier by design; `for` does not consume an iterator |
| Serialization | Derived JSON over an ordinary `std.json` loaded from the embedded standard-source registry: one encoding per type, exact integers, byte arrays, labeled variants, external names and path-aware errors | A type has an encoding only when its module imports `std.json`; map values and reused generic values need `Copy` |
| Compiler queries | Typed holes, `expectedType`, `allowedEffects`, `contextFor` with authority, ownership, cleanup and suspension facts, and `prefixTypability` with witnesses, through `serve`, MCP and the LSP | The LSP's hover, completion, definition, diagnostics and fix-it code action and one MCP tool call are `tested`; fits, `expectedType`, rename, `prefixTypability`, `serve` and MCP version negotiation are `implemented`, with no retained test since the test cut of 2026-11-14. A diagnostic-free published program can supply a one-check prefix witness; fallback search may use up to three checks. Paired 10K and 100K latency qualified at `80cf76c` on one machine, the laptop reference machine [ADR-0171](docs/decisions/0171-quiet-host-measurements-run-on-the-laptop-runner.md) names ([scale results](benchmarks/scale/RESULTS.md#candidate-80cf76c-on-the-laptop-reference-machine)) |
| Tooling | Every command in the [CLI reference](site/src/content/docs/reference/cli.md); `wzi --help` at the same revision is the fact | No released editor integration |
| Editor publication | Prepared updates publish all affected programs and authoritative buffers together; dropped candidates preserve the published revision | [Verified input reuse and rollback](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/editor-publication-2026-09-05.md); configurable editor and query operations enter [declared compiler limits](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/compiler-budgets-2026-09-06.md). Completed and partially completed checker results have tested producer-side cleanup admission. Request-scoped query answers, active request-error messages, recoverable load failures, and semantic rename rejections use controlled normal retirement at their publication or conversion boundary. The language server cancels withdrawn requests and bounds queued frames and bytes without blocking cancellation. Shared services admit aggregate program, module, text and buffer state before publication; LSP file authorities are local-only. The [historical soak](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/benchmarks/editor-retention/RESULTS.md) covers twelve input, trait and arena dimensions at its named revision. The current ordinary gate covers twenty-one semantic and thirty-three ordinary owner dimensions, including one retirement-bill scalar per owned inference, linearity and effect result, with flat byte and owner floors across seven workloads; the [retention soak](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/benchmarks/editor-retention/RESULTS.md#soak-at-80cf76c) and the nightly compiler-memory job qualify them at `80cf76c`, within one release run on one machine, the laptop runner |
| Portable bytecode | A verified, budgeted scalar v1 contract and detached runner; the [Wizard's OS scalar handoff](docs/os-userland.md#scalar-compiler-handoff) names the evidence its qualification needs, and the runner for it is not built | The pinned two-clean-build qualification and its runner, Wizard's OS adapter, target ABI result, full-language compatibility, OS gate, G-082, and Foundation Gate 1 remain open |

CI defines accepted-example checks for Linux, macOS and Windows, with an additional
Linux CLI check and a nightly differential/rehearsal soak. Ordinary Linux jobs and the
site build select the laptop runner; Windows, macOS and coverage select GitHub-hosted
runners and start only on a public repository, and the nightly jobs run on request. The
[M1 declaration](docs/declarations/m1.md) rests on the merge tier on Windows 11 and on the laptop
Linux runner's compiler-memory, AddressSanitizer, soak, coverage, fuzz and Miri jobs at `80cf76c`,
which `scripts/nightly.py` runs unattended outside Actions; those manifests, not the hosted
scheduled jobs, are the nightly evidence. The coverage job has since been retired
([ADR-0200](docs/decisions/0200-the-integrator-declares-m2-on-what-a-tier-runs.md)), and Miri,
retired with it, returned on 2026-11-21 over the native tier's direct helper and view unit tests;
the nightly jobs are now compiler-memory, fuzz, AddressSanitizer, Miri and soak, and the Miri job
has not yet run. No Actions run is bound to `80cf76c`. macOS has never been exercised, no hosted runner has
executed a job, and hosted platform qualification remains open.

## Implemented but experimental or incomplete

M1 and every M1 row except the four that continue past it are held at `80cf76c`
([declaration](docs/declarations/m1.md)); each entry below states where
its behavior stops. WZA numbers name findings of the
[audit suite](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/evals/leetcode/FINDINGS.md), which runs a catalogue of algorithm tasks through the
compiler. The [audit qualification](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-15-m2/evals/leetcode/qualification.json) was rebuilt at `80cf76c`:
all ten comparison families and the full catalogue ran, and 130 of 150 tasks are qualified.
Those 130 stay in the tree as the [comparison suite](evals/leetcode/README.md), which the corpus
runs in Wizzy and `compare.py` runs against Python, Go and Rust.
A function's plain `<T>` is copyable, so a shared list passes to it and slices there without a
copy (WZA-011); slicing a list whose elements may be linear is refused, so spec/03's O(1) slice law
holds wherever a slice is allowed
([ADR-0179](docs/decisions/0179-a-function-type-parameter-is-copyable-unless-marked-resource.md)).
G-029, G-092, G-110 and G-120 keep their later delivery stages open. G-030's acceptance is the
study's executable answer keys; the six-reader study is G-136, a Gate 2 item whose readers are
fresh agent sessions
([ADR-0166](docs/decisions/0166-the-reader-study-gates-the-public-preview.md),
[ADR-0218](docs/decisions/0218-the-integrator-holds-a-milestone-on-retained-evidence-and-fresh-agents-stand-in-for-outside-readers.md)).
No predictability result is claimed until it holds, and its result will not show that
programmers predict Wizzy.

- **Native tier.** Cranelift lowering executes hot regions inside a VM run and is covered
  by VM/native differential tests. Only tests and the benchmark and allocation runners reach
  it: `wzi run` executes on the VM, and `wzi build` emits the portable image. Ahead-of-time
  native is G-109 and is not built ([ADR-0180](docs/decisions/0180-two-engines-with-separate-jobs.md)).
- **WIR-M image.** Compiling a program encodes it to one canonical image with no absolute path and
  decodes it through the WIR-M verifier, so every VM run in `wzi run`, `wzi test` and the corpus is an
  image run and the VM reads nothing from the checker. A sample of the corpus, and every program in the
  soak, compiles to one image twice and from a second checkout. No command reads or writes an image
  file yet, and the verifier does not prove value kinds, so an image is as trusted as the compiler that
  made it ([ADR-0214](docs/decisions/0214-wir-m-has-one-image-and-the-substrate-reads-it-through-the-verifier.md)).
- **Exact standard streams.** `io.write`, `io.write_bytes`, `io.flush` and `io.read_bytes(n)` write and
  read standard output and input exactly, ambient and through `Console`, on every engine; the
  simulation driver's standard streams are bytes
  ([ADR-0215](docs/decisions/0215-standard-output-and-input-are-exact-byte-streams.md)).
- **Query spine routing.** The CLI and the shared service run on the compiler-owned query
  spine ([ADR-0143](docs/decisions/0143-the-compiler-owns-its-incremental-state.md)): the
  inputs, the phase and whole-program results and a session's versions are records in
  generational arenas under roots. Dependency-validated
  reuse of constant, function, test, linearity, cleanup and effect results is `implemented` and `tested`, with fresh-check comparisons and
  retained result identities ([spine record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/compiler-owned-spine-2026-10-02.md));
  editor queries retain source and position indices and prepare isolated candidates after
  validating the public snapshot
  ([measurements](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/benchmarks/scale/RESULTS.md#2026-10-07-consumed-inference-evidence-and-editor-admission)).
  The controlled retention query and its success, budget refusal, failure, cancellation
  and panic controls are `tested`
  ([owner observation record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/compiler-budgets-2026-09-06.md#2026-10-09-semantic-archive-owner-observations));
  those ordinary observations do not refresh historical soak qualification. The
  [2026-10-10 compiler matrix](benchmarks/scale/RESULTS.md#2026-10-10-current-compiler-matrix)
  measured inside Tier A's values on the regular 100K workload at `0476ae39` on the owner's desktop, and the
  laptop, the reference machine since
  [ADR-0171](docs/decisions/0171-quiet-host-measurements-run-on-the-laptop-runner.md),
  measured inside them at `80cf76c` with [ADR-0172](docs/decisions/0172-tier-a-cold-open-on-the-laptop-is-scaled-by-the-measured-ratio.md)'s 7.41 s cold open ([scale results](benchmarks/scale/RESULTS.md#candidate-80cf76c-on-the-laptop-reference-machine)).
  These values are information since [ADR-0176](docs/decisions/0176-performance-numbers-are-information-not-doors.md),
  and a current measurement at 1M lines has yet to be reported.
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
  implementation and CLI boundary are
  `tested`, and G-058 is held at `80cf76c` ([declaration](docs/declarations/m1.md)).

- **Inference transactions and checker ownership.** One transaction owns every
  speculative checker mutation, and probing, patterns, exclusivity, marks, hole fits
  and trait obligations each have one state owner with unit tests; G-021 and G-022 are
  held ([declaration](docs/declarations/m0.md),
  [record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/inference-transactions-2026-09-05.md)).

- **Compiler budgets.** Public `*_with_request` queries take a caller-created
  `CompilerRequest`; every operation in the six configurable frontends enters its work,
  storage, diagnostic and answer limits, and refusal returns `compiler-program-limit`,
  `compiler-answer-limit`, `compiler-budget-exceeded`, `compiler-cancelled` or
  `compiler-allocation-failed`. `check`, `fmt`, `fix`, `serve`,
  `lsp` and `mcp` accept a validated `--compiler-limits` object, other commands use `V1`,
  and the migrated convenience surface uses an internal unbounded profile while still
  returning typed allocation failures.
  [ADR-0177](docs/decisions/0177-three-kinds-of-compiler-limit.md) sorts the limits into program, answer and request limits; an
  editor and a cold check can differ only in whether a request stops near a request limit.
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
  the compiler-budget fuzz target belonged to the seven-target matrix on which G-025 is
  held; the matrix has six targets since the test cut and that target is gone ([fuzzing record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/fuzzing-matrix-2026-09-10.md),
  [declaration](docs/declarations/m1.md)); no hosted runner has
  executed it. The retained-state plateau G-024 requires is `tested`, within one release
  run on one machine, by the
  [editor-retention soak at `80cf76c`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/benchmarks/editor-retention/RESULTS.md#soak-at-80cf76c)
  on the laptop runner, and the laptop's scale matrix at the same revision records inference reuse
  inside Tier A's values ([scale results](benchmarks/scale/RESULTS.md#candidate-80cf76c-on-the-laptop-reference-machine)). G-024 is
  held on that evidence ([declaration](docs/declarations/m1.md));
  a current 1M-line measurement has yet to be reported.

- **Guest-call budget.** G-027 implements validated default and explicit profiles, per-task
  admission, typed host failures, CLI controls, profile-bound replay and native continuations.
  One fixed lawful countdown runs through 65,536 simultaneous calls on eight backend/profile
  paths on Windows. G-027 is held on local Windows GNU and Linux gates
  ([declaration](docs/declarations/m0.md)); hosted platform qualification remains open.

## Specified but not implemented

OS sandboxing of a program or of a child process, a network package registry, Wasm output from Wizzy and
ahead-of-time native are specified and unbuilt; each sits in its milestone in the
[program map](ROADMAP.md#program-map). Actors and `Shared<T>` are accepted but
have no spec chapter yet, and they land at M6, after the first public preview
([ADR-0135](docs/decisions/0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md)); see
[Accepted and not yet specified](#accepted-and-not-yet-specified).
Tagged strings are deferred from active scope. The theory track's evidence classes are the
[Proofs row](#wizzy-status) above.

**Wizzy does not compile to Wasm.** CI type-checks `wizc` for
`wasm32-unknown-unknown` with `cargo clippy` and warnings denied, which keeps target-specific
dead code from accumulating and generates no code. A type-check is not a backend: nothing emits Wasm.
Hosting a component and calling a native library are built and are listed above
([ADR-0128](docs/decisions/0128-there-are-two-foreign-boundaries.md)).

**Self-hosting does not exist.** The Wizzy compiler in `compiler/` lexes, parses and formats: the
corpus runner checks it with warnings denied, holds it to canonical format, and compares its dump of
tokens, syntax tree, syntax diagnostics and canonical text with stage 0's on a sample of inputs in the commit tier
and on every input in the ignored sweep
([ADR-0220](docs/decisions/0220-the-wizzy-compiler-is-a-package-measured-against-stage-0-by-dump.md)).
It does not yet check or build a program, so it is not a compiler that builds the compiler. The gate it waits on is Gate 1, the Foundation and Bootstrap Baseline
([ADR-0126](docs/decisions/0126-stability-is-earned-in-stages.md),
[ADR-0127](docs/decisions/0127-self-hosting-closes-the-compiler-not-the-runtime.md),
[readiness](docs/launch/readiness.md#gate-1-foundation-and-bootstrap-baseline)), and that
gate is not held: the integrator holds it when every Gate 1 item holds at one revision
([ADR-0218](docs/decisions/0218-the-integrator-holds-a-milestone-on-retained-evidence-and-fresh-agents-stand-in-for-outside-readers.md)),
and no commit creates it by the passage of time.

## Accepted and not yet specified

[ADR-0131](docs/decisions/0131-identity-lives-in-an-owned-graph-domain.md) and
[ADR-0135](docs/decisions/0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md)
accept the following with no spec chapter and no code. Each record names the milestone
that specifies and builds it; until then the reserved spellings are landing sites, not
syntax. The other records of that group are implemented and listed above: `Transfer`, systems
numerics and bytes, the six ergonomic forms, the two foreign boundaries, host modes with build
plugins, and `supervise`.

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
  and the CLI, the corpus runner and the integration harnesses run on ordinary threads. Complete
  compiler and service cases pass on ordinary Windows and Linux threads, and G-020 is
  held on those local gates ([declaration](docs/declarations/m0.md)). The hosted
  matrix has never run, and sampled frame-address measurements are observations, not
  total stack bounds ([repair evidence](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/compiler-stack-repair-2026-09-05.md)).
- **Registry metadata has no freshness.** A package's `owners.toml` and `versions.toml` are signed
  without a version or a snapshot and `yanked` is unsigned, so whoever can write a registry directory can
  serve an older signed owners file (after a namespace transfer, letting the superseded key publish to
  consumers that locked before the transfer), hide newer versions, or clear `yanked`. Gate 1's registry is
  a local directory its user writes; a signed snapshot is a
  [decision point](ROADMAP.md#decision-points) due before any public registry exists
  ([ADR-0223](docs/decisions/0223-eight-corrections-close-the-security-audit.md)).
- **Supervision bounds call depth and component fuel only.** A supervised child can exhaust process
  memory, which aborts the process, or hold its parent open through a `close` that blocks; a
  `supervise` contains panics, resource limits and component traps, not memory or time.
- **An image carries no native evidence.** A WIR-M image holds a program's entry effects but none of
  its native or ambient reaches, so no command reads an image from a file, and a launch from one opens no
  library; G-109's record states how an image launch is authorized before that changes.
- Native library loading has run only on Linux and Windows. On macOS and the BSDs the loader maps a
  private copy of the verified bytes from the temporary directory, as Linux maps a sealed copy, so a
  library's `@loader_path` or `$ORIGIN` dependencies resolve beside the copy, not the original, and a
  `noexec` temporary directory refuses the load. Windows loads the verified path while the open file
  denies writers and deleters; it has no load from a handle, so a swap of a parent directory between
  the check and the load is excluded only by NTFS refusing to rename a directory that holds an open
  file, which no test exercises.
- Deadlock is a runtime error. The language offers no static liveness guarantee.
- A running program has no memory budget. The guest call-depth budget stops explicit
  recursion near its 65,536 default, but implicit cleanup is exempt and depth bounds neither
  total live frames, task creation, memory nor steps
  ([spec 07](docs/spec/07-errors.md#guest-call-depth-budget)), so a `close` that creates a
  resource in its own cleanup grows memory until the host aborts the process. A memory budget
  is future work, not an M1 repair.
- Scheduling is single-threaded and reproducible under controlled inputs. That is a property of this
  scheduler, not a language guarantee, and a program cannot ask for the same result under a
  different schedule ([ADR-0182](docs/decisions/0182-scope-deterministic-leaves-the-language.md)).
- The closed scalar v1 contract's [qualification procedure](docs/os-userland.md#scalar-compiler-handoff)
  requires a source-bound two-clean-build comparison, which remains pending. A passing
  measurement would not establish reproducible compiler binaries, package builds, other
  artifacts, or the whole language. Package builds are locked and rebuild offline to the same program identity on Linux, and the
  reproducible self-hosting fixed point remains M4 work in the
  [program map](ROADMAP.md#program-map). Runtime behavior varies through declared host
  effects and through concurrency.
- Some accepted decisions have had no test since the test cut of 2026-11-14 and are kept by
  review at each milestone instead, which runs once a milestone and fails nothing between reviews;
  [ADR-0213](docs/decisions/0213-ten-corrections-close-the-m3-records-audit.md) lists them, and each milestone's gate record names them as limitations.
- Evidence is not law. Studies and raw records live outside the tree at the
  [evidence tag](https://github.com/wizards-ecosystem/wizards-ink/tree/evidence-2026-11)
  ([ADR-0174](docs/decisions/0174-evidence-lives-outside-the-tree-and-a-declaration-is-a-page-plus-a-tag.md)),
  and accepted ADRs and the spec override all of it.

## Performance evidence

These numbers are information, not a gate
([ADR-0176](docs/decisions/0176-performance-numbers-are-information-not-doors.md)), and they
describe the native tier, not `wzi run`, which executes on the VM. At `80cf76c`
the seven native workloads were compared with paired Go programs twice on the laptop reference machine
[ADR-0171](docs/decisions/0171-quiet-host-measurements-run-on-the-laptop-runner.md) names
(Intel Core i7-10510U, `rustc 1.97.1`, Go 1.27.0), five samples each time.
Ratios run from 0.252 to 2.493 times Go, and `cow_unique` and `green_fanout` are the rows above
1.5 times Go in both samples ([results](benchmarks/memory/RESULTS.md#candidate-80cf76c-on-the-laptop-reference-machine)).
1.5 was the project's bound until ADR-0176 retired it, and no M1 row or stage took it as acceptance.
The owner's desktop (Intel Core i7-13700KF) had four rows above it at `b3a2f79`
(`alloc_churn`, `cow_unique`, `green_fanout` and `frame_reuse`) and
none at `bd730d6`, in a record whose `green_fanout` was flattered by a CPU pin:
unpinned, it measures 1.023 there, not 0.757. That is not a general claim that Wizzy is faster than
Go, and it says nothing about variance across machines. Every retained run is at the
[evidence tag](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/benchmarks/memory/RESULTS.md).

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
The status block between the `status:start` and `status:end` markers is staged into the
site, and [README.md](README.md) summarizes it in one paragraph. Any change that marks a milestone or gate held updates this page, the matching
claims-matrix rows, and the readiness boxes in the same change. A claim review is required
at every candidate SHA. A fresh agent that did not write the change makes it, reading the
documentation at that SHA
([ADR-0218](docs/decisions/0218-the-integrator-holds-a-milestone-on-retained-evidence-and-fresh-agents-stand-in-for-outside-readers.md)).
That review is weaker than one by an independent person, because the agent shares its
model's blind spots.
