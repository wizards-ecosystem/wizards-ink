# Wizzy status

This page records implemented behavior, limitations, and evidence for the current tree.
[ROADMAP.md](ROADMAP.md) owns planned work and sequence; the accepted
[decisions](docs/decisions/) and [specification](docs/spec/) govern both.

<!-- status:start -->
Wizzy is **experimental and not for production use.** The workspace version in [Cargo.toml](Cargo.toml) is the Foundation Baseline candidate. Toolchains are released only on [GitHub Releases](https://github.com/wizards-ecosystem/wizards-ink/releases); a version that is not listed there has not been released.

| Fact | State | Evidence |
| --- | --- | --- |
| Program milestone | M0 held at `57a1d77` ([declaration](docs/declarations/m0.md)), M1 at `80cf76c` ([declaration](docs/declarations/m1.md)) with the later stages of G-029, G-092, G-110 and G-120 still open, and M2 at `6af4707` on the Linux reference host ([declaration](docs/declarations/m2.md)) with its Windows and macOS clauses moved to G-139; no later milestone is held | [ROADMAP.md](ROADMAP.md#program-map) |
| Root capability | A permitted launch hands `fn main(caps: Caps)` an unforgeable root, and `std.fs`, `std.env`, `std.time`, `std.random`, `std.io`, `std.process`, `std.net` and `std.secrets` narrow it into capability values that their operations take; the ambient forms of those operations remain, so a program that takes no `Caps` is still ambient, and only a dependency's public functions are refused ambient authority | [ADR-0184](docs/decisions/0184-a-capability-is-a-value-its-minting-module-narrows.md) |
| Self-hosting | The compiler in `compiler/` formats, checks and emits WIR-M for a subset that includes its own source. The bootstrap check compares two native generations. Production tools, full parity and the frozen seed remain open. | [bootstrap procedure](docs/design/compiler-architecture.md#reproducing-the-compiler) |
| Packages | Held on Linux with M2: `wzi.toml`, minimal-version resolution, `wzi.lock`, a directory registry with signed provenance, the install diff with `allow`, `warn` and `deny` policy, and build plugins whose Wizzy code runs in a declared sandbox while the tools they start run with host authority; the registry is a local directory, nothing fetches over a network, and no Windows or macOS run exists | [chapter 14](docs/spec/14-packages.md) |
| WebAssembly and native | M2 covers the Linux VM. Wizzy can instantiate Wasm components and call declared native C-ABI libraries. It emits a console-only core Wasm module for the scalar subset. Native aggregates are not passed by value. Opaque native code can exercise full process authority. A restricted launch needs `--allow native:<module>.<binding>` for either class of binding. | [chapter 15](docs/spec/15-foreign-boundaries.md) |
| Multicore | One host thread; the scheduler is single-threaded and reproducible under controlled inputs, which is a property of this scheduler, not a language guarantee, and a program cannot ask for the same result under a different schedule ([ADR-0182](docs/decisions/0182-scope-deterministic-leaves-the-language.md)) | [ADR-0135](docs/decisions/0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md) |
| Graph domains | Part of level `2026`, because the freeze covers what compiles ([ADR-0122](docs/decisions/0122-the-freeze-covers-what-compiles.md)): from Gate 1 an incompatible change to them is owed a supported migration, while G-096 stays open. `Arena`, `Handle`, `Graph` and `Link` are prelude types written in Wizzy, with `a[h]`, `g[n]` and `g[l]` as checked index places and `for` over an arena, on the VM and the native tier. A domain shows its tag and slots, and persists through `snapshot`/`restore` and the plain records std.json encodes rather than ADR-0206 item 11's direct encodings. Known gaps: the `arena full` panic names no place, a handle has no plain form, and `domain_slots_reclaimed` counts at an arena's final release, not as a drain cursor advances, because a slot list drains wholesale. The ordinary heap stays acyclic and there is no cycle collector | [ADR-0131](docs/decisions/0131-identity-lives-in-an-owned-graph-domain.md), [ADR-0206](docs/decisions/0206-a-graph-domain-is-a-tagged-value-whose-handles-are-checked-positions.md) |
| Proofs | T2 authority soundness, T8 capability safety and T9 manifest soundness (law 1), T3 and T4 value semantics and exclusivity (law 2), T10 and T11 transfer and cleanup (law 3), T7 scope and termination quiescence and T12 fault containment (law 4), T13 simulation adequacy (law 6) and T1 type soundness, on which laws 2 and 3 rest, are `argued` on paper in [the argued cases](docs/formal/arguments.md), each with its premises and an adversarial matrix of corpus programs; T5 data-race freedom (law 5) and T6 production preemption are `specified`, T5 until the multicore runtime exists; none is `mechanized`. An ignored sweep runs every schedule of each concurrent law program on the oracle, counting owners at every step, for a program of at most 256 schedules of at most 100,000 steps; a larger one is named, not explored | [formal design](docs/design/formal.md) |
| Release | The one [progress snapshot](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/progress-release-2026-10-11.md) held source and evidence only; its release is withdrawn and its tag stays. The release workflow builds toolchain archives for x86-64 Linux only, GNU and musl, holding the compiler written in Wizzy ([ADR-0244](docs/decisions/0244-the-first-preview-offers-x86-64-linux-only.md)); the eleven crate names it publishes were claimed on crates.io with `0.0.0` placeholders by 2026-12-22 | [registry status](STATUS.md#release-readiness) and [launch readiness](docs/launch/readiness.md#gate-2-public-preview) |
<!-- status:end -->

Versions name gates, not maturity. Gate versions start at `v0.3`, to which M0 to M3 belong;
`v0.1` and `v0.2` name earlier language surfaces and their example corpora, which this
toolchain runs. A crate version names the gate it corresponds to
([tooling](docs/design/tooling.md)), and is published only once that gate is declared held.

## Implemented and tested

| Area | What holds | Where it stops |
| --- | --- | --- |
| Core language | The v0.1 and v0.2 surfaces and the six M1 forms (`if let` and `while let`, ordering chains, optional import aliases, two-phase `inout`, labeled payloads, struct updates) run, format and check | An experimental implementation, not a stability promise; under G-055 no further syntax enters before the Foundation Baseline without a superseding owner decision and an accepted program |
| Numerics and bytes | `Int8` to `Uint128` with exact contextual literals, the bit operators, raw `Float32` and `Float64`, and `Bytes` with copy-on-write slices, endian access, checked UTF-8 and byte file I/O, on the VM and the native tier | Native code lowers 128-bit arithmetic, raw `%` and byte operations directly; portable bytecode v1 refuses the domains |
| Bytecode VM | The engine behind `wzi run`, `wzi test` and the REPL | Structured concurrency runs on the VM and as native code. [ADR-0180](docs/decisions/0180-two-engines-with-separate-jobs.md) |
| Independent semantic checks | Mathematical integer expectations check integer arithmetic; the bounded Core references that covered calls, control, snapshot captures, owner delivery, cleanup and suspension are not in the tree. Structural, initialization, ownership and borrow validation surrounds ownership optimization. Pointwise primitive facts check typed operands, annotations, returns and ordered call seating. Debug source and memory-rewrite inspections are implemented and tested | [Selected conformance and sensitivity evidence](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/semantic-oracles-2026-09-05.md) and [pass contracts](docs/design/compiler-architecture.md#pass-contracts); unknown projected and producer-classified representations remain a trust boundary. The references admit named finite subsets; suspension observations certify a bounded protocol, and translation checks do not prove arbitrary native code. Every oracle test passed in the merge tier at `80cf76c`, on which G-023 is held ([declaration](docs/declarations/m1.md)); the current checks include the WIR-M verifier on every compiled program, the corpus on both engines and the [generated differential and metamorphic samples](crates/wizc/tests/differential.rs). The reference oracle in `crates/wizcore` runs Core's sequential, cleanup and concurrent rules (tasks, scopes, channels, cancellation, `supervise` and the fuel scheduler), and the corpus requires the VM's output from every program inside its coverage and replays every distinct PCT schedule of the concurrent ones ([ADR-0224](docs/decisions/0224-a-core-machine-is-the-oracle-the-engines-are-checked-against.md)): the commit tier judges every program that claims a Core rule and a fixed third of the rest, and the full sweep in the nightly soak fails if it judges fewer than 543 corpus `run` programs. Both engines charge scheduling fuel at a loop's back-edge, at a counted loop's increment and at each call or task entry, as Core charges one unit an iteration under `[R-SCHEDULE]` and one an entry, and the WIR-M verifier refuses a body with a cycle that passes neither a back-edge nor an increment |
| Interfaces | Explicit `interface` and `conform` declarations, coherent conditional conformance, UFCS requirements and authority ceilings; the eight interface acceptance programs run on the applicable backends; `try` converts a differing error through its one `ConvertsTo` conformance on the `Err` path | [Implementation and tests](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/explicit-interfaces-2026-10-02.md); G-046 is held at `80cf76c` ([declaration](docs/declarations/m1.md)). All eight run as native code in the corpus comparison |
| Effects | Rank-1 inference across the call graph; `uses` checked both ways; stored and returned function types carry effect rows ordered by inclusion, and a value is held to the row it flows into | By-value and `read` parameter callbacks stay capture-polymorphic; an `inout` function slot has a fixed row; `wzi fix` does not write rows |
| Authority | Compiler-computed report; whole-program `--allow` and `--deny-all` narrowing at launch, for `run`, `test` and `repl`; the root `Caps` it authorizes handed to `fn main(caps: Caps)` | Capability values narrow the root for the filesystem, environment, clocks, randomness, the console, processes, the network and secrets; scoped `--allow effect:target` grants are enforced and `--audit` writes a run report. A restricted launch refuses a program that reaches a `trusted-native` or `opaque-native` binding, directly or through a constant or default argument, unless `--allow native:<module>.<binding>` names it, and refuses a `native:` grant that names no binding it reaches ([ADR-0208](docs/decisions/0208-two-corrections-close-the-claims-audit.md), [ADR-0212](docs/decisions/0212-a-restricted-launch-names-every-native-binding-it-runs.md)). A child process runs with host authority and there is no OS sandbox; held with M2 at `6af4707` ([declaration](docs/declarations/m2.md)) |
| Resources | Structural linearity, one unwind, derived reverse-order cleanup; every deferred-drop drain keeps the per-turn bound, teardown included, through synthetic teardown turns, which is `implemented`: no test reads the drain counters | `fs.File`, `process.Child`, `process.Pipe`, `net.Listener` and `net.Socket` are the standard-library resource handles; some data positions stay forbidden |
| Concurrency | Green tasks, scopes, channels, cancellation, deterministic simulation; `Transfer` is derived structurally, a resource moves between tasks with one owner and one close at every handoff (`argued` as T10 and T11 in [docs/formal/arguments.md](docs/formal/arguments.md), `tested` by `crates/wizc/tests/programs/laws/`), crossings are counted as move, copy or promote, a scope closes its children's leftover results in its own task at exit, a channel closes its queued resources where the binding or parameter holding its last handle is released at the end of its block ([ADR-0209](docs/decisions/0209-observable-cleanup-is-lexical.md); a temporary handle passed by value is the callee's parameter and goes when the callee returns), children still blocked when their owner finishes unwinding under a deadlock pass with their results to the scope above, and no task handle outlives its scope | One host thread; no shared mutable state; a copy at a crossing is copy-on-write sharing in this runtime |
| Collections | Insertion-ordered maps and sets over one tombstoned representation; deque drains, `insert_if_absent`, the `Iterator` interface and the aggregate helpers the graded catalogue needed | Native code holds every map and set in its own table. The `for` loop uses the [iterable types in the spec](docs/spec/04-expressions-and-control-flow.md#loops-one-spelling-per-intent). |
| Serialization | Derived JSON over an ordinary `std.json` loaded from the embedded standard-source registry: one encoding per type, exact integers, byte arrays, labeled variants, external names and path-aware errors | A type has an encoding only when its module imports `std.json`; map values and reused generic values need `Copy` |
| Compiler queries | Typed holes, `expectedType`, `allowedEffects`, `contextFor` with authority, ownership, cleanup and suspension facts, and `prefixTypability` with witnesses, through `serve`, MCP and the LSP | The LSP's hover, completion, definition, diagnostics and fix-it code action and one MCP tool call are `tested`, as are the `expectedType` answer `wzi query` gives for one hole and the match between its full and brief `fits`. The [tool sessions](compiler/frontends.json) ask the Rust and the Wizzy compiler the same questions over `serve`, MCP and the LSP, among them fits, `expectedType`, `prefixTypability`, rename and MCP version negotiation, and fail when the replies differ. They show that the two compilers agree, not that a reply is right: only three refused renames have a written answer. A diagnostic-free published program can supply a one-check prefix witness; fallback search may use up to three checks. Paired 10K and 100K latency met its bounds at `80cf76c`, except the 5 s cold open at 100K, on one machine, the laptop reference machine [ADR-0171](docs/decisions/0171-quiet-host-measurements-run-on-the-laptop-runner.md) names ([scale results](benchmarks/scale/RESULTS.md#candidate-80cf76c-on-the-laptop-reference-machine)) |
| Tooling | Every command in the [CLI reference](site/src/content/docs/reference/cli.md); `wzi --help` at the same revision is the fact. A Visual Studio Code extension in [editors/vscode](editors/vscode/README.md) highlights `.wzi` and starts `wzi lsp` | The extension is built from source and installed from a local `.vsix`; it has no marketplace release and no test |
| Editor publication | Prepared updates publish all affected programs and authoritative buffers together; dropped candidates preserve the published revision | [Verified input reuse and rollback](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/editor-publication-2026-09-05.md); configurable editor and query operations enter [declared compiler limits](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/compiler-budgets-2026-09-06.md). Completed and partially completed checker results have tested producer-side cleanup admission. Request-scoped query answers, active request-error messages, recoverable load failures, and semantic rename rejections use controlled normal retirement at their publication or conversion boundary. The language server cancels withdrawn requests and bounds queued frames and bytes without blocking cancellation. Shared services admit aggregate program, module, text and buffer state before publication; LSP file authorities are local-only. The [historical soak](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/benchmarks/editor-retention/RESULTS.md) covers twelve input, trait and arena dimensions at its named revision. The current ordinary gate covers twenty-one semantic and thirty-three ordinary owner dimensions, including one retirement-bill scalar per owned inference, linearity and effect result, with flat byte and owner floors across seven workloads; the [retention soak](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/benchmarks/editor-retention/RESULTS.md#soak-at-80cf76c) and the nightly compiler-memory job qualify them at `80cf76c`, within one release run on one machine, the laptop runner |
| Portable bytecode | A verified, budgeted scalar v1 contract and detached runner; the [Wizard's OS scalar handoff](docs/os-userland.md#scalar-compiler-handoff) names the evidence its qualification needs, and the runner for it is not built | The pinned two-clean-build qualification and its runner, Wizard's OS adapter, target ABI result, full-language compatibility, OS gate and Foundation Gate 1 remain open |

Every workflow runs on GitHub's standard runners, and only while the repository is public.
[CI](.github/workflows/ci.yml) runs the Linux checks on request or at release,
[platforms](.github/workflows/platforms.yml) reruns the host-dependent checks on Windows and macOS on
request, the [site build](.github/workflows/site.yml) runs on request, and
[pull request checks](.github/workflows/pr.yml) run on each pull request.
[Verify](.github/workflows/verify.yml) runs the landing check, the deep checks and the night on request. The
[run list](https://github.com/wizards-ecosystem/wizards-ink/actions) shows which have run. These
definitions do not qualify a host.

The [M1 declaration](docs/declarations/m1.md) rests on the merge tier on Windows 11 and
the Linux reference host's retained compiler-memory, AddressSanitizer, soak, coverage,
fuzz and Miri results at `80cf76c`. No Actions run is bound to that revision. Coverage
has since retired ([ADR-0200](docs/decisions/0200-the-integrator-declares-m2-on-what-a-tier-runs.md)).
Current [overnight checks](CONTRIBUTING.md#checks-run-in-tiers) run on a Linux build host or in Actions, except the benchmarks.
Hosted platform qualification remains open.

## Implemented but experimental or incomplete

Each entry below states where its behavior stops. WZA numbers name findings of the
[audit suite](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/evals/leetcode/FINDINGS.md), which runs a catalogue of algorithm tasks through the
compiler. The [audit qualification](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-15-m2/evals/leetcode/qualification.json) was rebuilt at `80cf76c`:
all ten comparison families and the full catalogue ran, and 130 of 150 tasks are qualified.
Those 130 stay in the tree as the [comparison suite](evals/leetcode/README.md), which the corpus
runs in Wizzy and `compare.py` runs against Python, Go and Rust.
A function's plain `<T>` is copyable, so a shared list passes to it and slices there without a
copy (WZA-011); slicing a list whose elements may be linear is refused, so spec/03's O(1) slice law
holds wherever a slice is allowed
([ADR-0179](docs/decisions/0179-a-function-type-parameter-is-copyable-unless-marked-resource.md)).
G-030's acceptance is the
study's executable answer keys; the six-reader study is G-136, a Gate 2 item whose readers are
fresh agent sessions
([ADR-0166](docs/decisions/0166-the-reader-study-gates-the-public-preview.md),
[ADR-0218](docs/decisions/0218-the-integrator-holds-a-milestone-on-retained-evidence-and-fresh-agents-stand-in-for-outside-readers.md)).
No predictability result is claimed until it holds, and its result will not show that
programmers predict Wizzy.

- **Native tier.** Cranelift lowers the whole program to machine code with no VM fallback,
  and the corpus compares it with the VM in process. `wzi run` executes on the VM; `wzi build`
  links a standalone executable. A program the lowering cannot compile is refused, naming the
  first failing body and instruction (G-109,
  [ADR-0230](docs/decisions/0230-native-code-is-built-ahead-of-time-and-runs-only-what-it-compiled.md)). It links on
  x86-64 Linux only today: the Windows toolchain needs a windows-gnu-hosted Rust, whose `rust-mingw` libraries
  no other host offers, and has not been built. Standalone programs can load locked Wasm components.
  The GNU Linux runtime also supports locked native libraries. The static musl linker refuses a
  launch that opens a native library. See [foreign calls](docs/design/compiler-architecture.md#webassembly-inputs-and-outputs)
  for how the executable finds its artifacts.
- **WIR-M image.** Compiling a program encodes it to one canonical image with no absolute path and
  decodes it through the WIR-M verifier, so every VM run in `wzi run`, `wzi test` and the corpus is an
  image run and the VM reads nothing from the checker. A sample of the corpus, and every program in the
  soak, compiles to one image twice and from a second checkout. Standalone executables embed a launch
  record, not WIR-M. `wzi build --emit image` writes the scalar portable bytecode format. WIR-M images
  still rely on the compiler that produced them ([ADR-0214](docs/decisions/0214-wir-m-has-one-image-and-the-substrate-reads-it-through-the-verifier.md),
  [ADR-0230](docs/decisions/0230-native-code-is-built-ahead-of-time-and-runs-only-what-it-compiled.md)).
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
  those ordinary observations do not refresh historical soak qualification. On the laptop
  reference machine the regular 100K workload measured inside Tier A's values at `80cf76c`
  except cold open, which took 7.246 s against 5 s
  ([scale results](benchmarks/scale/RESULTS.md#candidate-80cf76c-on-the-laptop-reference-machine));
  the values are information
  ([ADR-0176](docs/decisions/0176-performance-numbers-are-information-not-doors.md)), and no
  current measurement at 1M lines exists.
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
  G-025 is held on a seven-target fuzz matrix that included a compiler-budget target, and
  the matrix now has eight targets, without it ([fuzzing record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/fuzzing-matrix-2026-09-10.md),
  [declaration](docs/declarations/m1.md)); no hosted runner has
  executed it. The retained-state plateau G-024 requires is `tested`, within one release
  run on one machine, by the
  [editor-retention soak at `80cf76c`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/benchmarks/editor-retention/RESULTS.md#soak-at-80cf76c)
  on the laptop runner, and the laptop's scale matrix at the same revision records the one-token
  edit at 0.747 s against Tier A's 1 s
  ([scale results](benchmarks/scale/RESULTS.md#candidate-80cf76c-on-the-laptop-reference-machine)). G-024 is
  held on that evidence ([declaration](docs/declarations/m1.md));
  a current 1M-line measurement has yet to be reported.

- **Guest-call budget.** G-027 implements validated default and explicit profiles, per-task
  admission, typed host failures, CLI controls, profile-bound replay and native call depth.
  One fixed lawful countdown runs through 65,536 simultaneous calls on eight backend/profile
  paths on Windows. G-027 is held on local Windows GNU and Linux gates
  ([declaration](docs/declarations/m0.md)); hosted platform qualification remains open.

## Specified but not implemented

OS sandboxing of a program or of a child process and a network package registry
are specified and unbuilt. Their milestones are in the [program map](ROADMAP.md#program-map).
The run on a bound Bedrock adapter remains open under [G-138](ROADMAP.md#bedrock-integration),
separate from the public preview. Actors are designed, not built: [ADR-0232](docs/decisions/0232-an-actor-serves-one-call-at-a-time-and-every-call-waits-for-its-reply.md),
[chapter 16](docs/spec/16-actors.md) and [Wizzy Core §6.5](docs/formal/core.md#65-actors) specify them, the parser still refuses
`actor`, and no engine or oracle runs them; they land at M6 (G-094). `Shared<T>` is accepted but
has no spec chapter yet, and it lands at M6, after the first public preview
([ADR-0135](docs/decisions/0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md)); see
[Accepted and not yet specified](#accepted-and-not-yet-specified).
[`[R-DEADLOCK]`](docs/formal/core.md#63-channels) in Wizzy Core says the deadlock panic carries the
wait-for graph as data. Neither engine builds that graph: the panic's message is one fixed sentence
that names no channel or task. Deadlock graphs are part of [G-097](ROADMAP.md#after-the-preview-m6).
Tagged strings are deferred from active scope. The theory track's evidence classes are the
[Proofs row](#wizzy-status) above.

**Self-hosting.** The [corpus runner](crates/wizc/tests/corpus/frontend.rs) checks the compiler
with warnings denied and compares its syntax, formatting, declarations and typed bodies with
stage 0. The compiler in Wizzy checks projects and emits images. The VM and native tier
run a sample plus required cases covering cleanup, typed holes and generated JSON codecs. The [bootstrap check](docs/design/compiler-architecture.md#reproducing-the-compiler)
compares builds from two directories. It still uses Rust for source verification, launch
authorization, code generation and linking. [Gate 1](docs/launch/readiness.md#gate-1-foundation-and-bootstrap-baseline)
and the [M4 checks](ROADMAP.md#v04-self-hosting-m4) remain open.

## Accepted and not yet specified

[ADR-0131](docs/decisions/0131-identity-lives-in-an-owned-graph-domain.md) and
[ADR-0135](docs/decisions/0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md)
accept expert shared memory with no spec chapter and no code. Each record names the milestone
that specifies and builds it; until then the reserved spellings are landing sites, not
syntax. The other records of that group are implemented and listed above: `Transfer`, systems
numerics and bytes, the six ergonomic forms, the two foreign boundaries, host modes with build
plugins, `supervise` and graph domains.

- Expert shared memory: direct shared memory in an expert library, multicore behind the
  green-task model
  ([ADR-0135](docs/decisions/0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md)).

## Known defects and limitations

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
- **Supervision does not bound time or memory the guest budget leaves out.** A `supervise` contains
  panics, resource limits (call depth, the guest memory budget and component fuel) and component
  traps. A supervised child can still hold its parent open through a `close` that blocks, and memory
  the budget does not count, such as a native library's, or a failed host allocation still ends the
  process. Containing a guest memory limit is `tested` on the VM and as native code by one corpus
  program.
- **WIR-M images run inside the toolchain.** A launch is derived from the verified image's own code:
  the effects of the host operations and the native bindings it can reach from its entry
  ([ADR-0237](docs/decisions/0237-a-launch-is-derived-from-the-verified-image-it-runs.md)); no command
  outside the corpus and the bootstrap harness yet runs an image read from a file. An image's code can
  construct a capability value with any bounds, so a scoped grant confines only the toolchain's own output:
  an image from another producer is confined by effect, not by scope.
- **The compiler written in Wizzy is partial.** Its offline loader reads path dependencies and
  cached registry trees, verifies signed releases and selects dependencies for an explicit
  target. It checks trust records for build steps, including native library digests; the digests of
  the external executables a step pins come from the Rust host.
  The migration rehearsal exercises both directions
  of an import across levels. It checks and lowers a `???` whether or not its type is inferred.
  Apart from the constants in the next item, its effect analysis answers every program stage 0
  analyses, and like stage 0 it counts a function value of unknown row, or a function with no checked
  body, as having unknown authority.
- **The compiler written in Wizzy fails on some constants.** A constant that holds functions inside a
  list, map or `Some` makes it fail, and it can accept a caller that does not declare their effects.
  The Rust compiler, which a build from source installs, checks and runs them.
- **A closure kept during a call can copy a variable the call holds.** The checker refuses a closure
  argument that uses a place the call holds `inout`. It does not yet refuse one that, while it runs,
  stores a closure or starts a task that copies another field of the same variable. Native code writes
  through an address it took before the call, so such a program is not known to be safe as native
  code. Bind the field before the call instead.
- **Some nested failures are reported wrongly.** When a task has several open scopes, is cancelled, or
  is inside a `close`, a failure one of its scopes stored can be dropped or reported in another order,
  and the VM and native code can disagree.
- **Some programs that check do not run.** A call that lends a variable holding a function literal,
  such as `swap(&step)`, passes `wzi check` and is then refused by the image verifier. A `<resource T>`
  function called with a channel or a function value may not build, and the two compilers can close
  that channel at different points.
- **Some generic programs do not build.** `wzi build` refuses some recursive generic functions that
  carry callbacks, channels or tasks.
- Native library loading has run only on Linux and Windows. On macOS and the BSDs the loader maps a
  private copy of the verified bytes from the temporary directory, as Linux maps a sealed copy, so a
  library's `@loader_path` or `$ORIGIN` dependencies resolve beside the copy, not the original, and a
  `noexec` temporary directory refuses the load. Windows loads the verified path while the open file
  denies writers and deleters; it has no load from a handle, so it refuses a library whose real path,
  as the open file reports it, is not the locked path under the project's real root, spelled exactly,
  which rules out a junction or symbolic link inside the project. A lock path that differs from the
  disk's spelling only in letter case or by a short 8.3 name is refused too, and the refusal names the
  disk's spelling. A swap of a real parent directory between the check
  and the load is then excluded only by NTFS refusing to rename a directory that holds an open file
  (`assumed`; no test exercises it). A junction above the project root is outside the check.
- Deadlock is a runtime error. The language offers no static liveness guarantee.
- **Some host calls stop every task.** All tasks share one host thread. A [host
  wait](docs/design/concurrency.md#host-waits), such as a timer or a socket read, parks only its own
  task. Other calls hold the thread until they return, and no other task runs meanwhile: a file
  operation, a write to standard output, closing a child process, a call into a native library or a
  component and, on Windows, a read of standard input.
- **Simulation does not run native libraries.** Under simulation a call to a native binding is answered
  by the binding's [Wizzy twin](docs/spec/15-foreign-boundaries.md#calling-a-binding), and a call to a
  binding with no twin is an error. A simulated run therefore exercises neither the library's code nor
  any state it keeps. That includes the baseline and every case of `wzi test --fault-matrix`; only the
  ordinary test run before them calls the library.
- **At most 64 name lookups run at once in a process.** `net.connect` and `net.listen` resolve a host
  name on a thread of its own, which counts until the system's resolver answers, even if the task has
  stopped waiting. A lookup past the limit fails at once with `net.Error`'s `Other`. A literal address
  needs no lookup.
- `wzi reduce` stops a test run that passes its timeout by killing the run's process group on Unix; on
  Windows it kills only the test's own process, so a child the test started can outlive the run.
- The WIR-M verifier, for image format 12, derives every register's type from the image's type table,
  each body's entry and the frames and annotations the compiler declares. It checks that each operand
  has the representation its instruction needs and that the types reaching a frame are within it.
  Which facts of an image native code relies on has not been traced against these checks. G-113
  requires verification of everything the engines rely on and a passing mutate-then-run check on
  images the Wizzy compiler emits
  ([ADR-0225](docs/decisions/0225-the-fixed-point-is-held-with-the-checks-it-cannot-replace-and-the-frozen-seed-keeps-running.md)).
- The guest memory budget does not count everything. Every execution has one budget its tasks share,
  2 GiB by default and at most, which `wzi run`, `wzi test` and `wzi repl` set with `--max-memory`;
  reaching it stops the allocating task with the typed `guest-memory` resource limit on the VM and as
  native code ([spec 07](docs/spec/07-errors.md#guest-memory-budget)). That is `tested` on the VM at
  limits of zero and 32 KiB and at the default on both engines. The budget leaves out the frames of
  implicit closes, values with no fields, the runtime's own task and scope records, native libraries,
  components and the compiler, and `wzi build` takes no such option, so an executable carries the
  default. A `close` that keeps creating a resource in its own cleanup is counted by neither budget
  while it stays in one task, and each engine stops it at a bound of its own (`tested`). Tasks that spawn
  tasks are charged for their handles, stacks and frames, but at a high limit the uncounted records can
  exhaust the host first.
- The closed scalar v1 contract's [qualification procedure](docs/os-userland.md#scalar-compiler-handoff)
  requires a source-bound two-clean-build comparison, which remains pending. A passing
  measurement would not establish reproducible compiler binaries, package builds, other
  artifacts, or the whole language. Package builds are locked and rebuild offline to the same program identity on Linux, and the
  reproducible self-hosting fixed point remains M4 work in the
  [program map](ROADMAP.md#program-map). Runtime behavior varies through declared host
  effects and through concurrency.
- Some accepted decisions have no test and are kept by review at each milestone instead, which runs once a milestone and fails nothing between reviews;
  [ADR-0213](docs/decisions/0213-ten-corrections-close-the-m3-records-audit.md) lists them, and each milestone's gate record names them as limitations.
- Evidence is not law. Studies and raw records live outside the tree at the
  [evidence tag](https://github.com/wizards-ecosystem/wizards-ink/tree/evidence-2026-11)
  ([ADR-0174](docs/decisions/0174-evidence-lives-outside-the-tree-and-a-declaration-is-a-page-plus-a-tag.md)),
  and accepted ADRs and the spec override all of it.

## Performance evidence

These numbers are information, not a gate
([ADR-0176](docs/decisions/0176-performance-numbers-are-information-not-doors.md)), and they
describe the native tier as it was at `80cf76c`, not `wzi run`, which executes on the VM. At `80cf76c`
the seven native workloads were compared with paired Go programs twice on the laptop reference machine
[ADR-0171](docs/decisions/0171-quiet-host-measurements-run-on-the-laptop-runner.md) names
(Intel Core i7-10510U, `rustc 1.97.1`, Go 1.27.0), five samples each time.
Ratios run from 0.252 to 2.493 times Go, and `cow_unique` and `green_fanout` are the rows above
1.5 times Go in both samples ([results](benchmarks/memory/RESULTS.md#candidate-80cf76c-on-the-laptop-reference-machine)).
That is not a general claim that Wizzy is faster than
Go, and it says nothing about variance across machines. Every retained run is at the
[evidence tag](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/benchmarks/memory/RESULTS.md).

## Release readiness

The [release workflow](.github/workflows/release.yml) publishes eleven crates: `wzi`, `wizc`, `wizrt`,
`wizrun`, `wizir`, `wizexec`, `wizcomp`, `wizgen`, `wizvm`, `wizwasm` and `wizhost`. All eleven names were claimed
on crates.io by 2026-12-22 with `0.0.0` placeholders, which are not released toolchains;
[the crate page](https://crates.io/crates/wzi) shows the current version. From the first release the crates
will hold the Rust compiler. `wizbin` and `wizbin-component`, the static process entries a standalone executable links, ship inside the x86-64 Linux archives and are not published to crates.io.
The release archives hold the compiler written in Wizzy and exist for x86-64 Linux only, GNU and musl:
nothing is built for Arm64 Linux, macOS or Windows
([ADR-0244](docs/decisions/0244-the-first-preview-offers-x86-64-linux-only.md)). The workflow
refuses to publish a compiler that a retained bootstrap of the same commit did not reproduce. There is no released editor integration.
The [progress snapshot](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/progress-release-2026-10-11.md)
retained source and evidence under
[ADR-0160](docs/decisions/0160-private-progress-snapshots-preserve-incubation.md).
Its release is withdrawn and only its tag, `progress-2026-10-11`, remains; it establishes no
compatibility baseline. The first promoted release waits on
[Gate 2, the public preview](docs/launch/readiness.md#gate-2-public-preview), which comes
after Gate 1 (the Foundation and Bootstrap Baseline) and after the v0.4 self-hosting fixed
point; every Gate 2 blocker passes at one immutable candidate SHA before release. The claim-by-claim position for public copy is
[docs/launch/claims.md](docs/launch/claims.md).

## Keeping this page true

This is the one place that states current status; the roadmap states sequence and gates.
The status block between the `status:start` and `status:end` markers is staged into the
site, and [README.md](README.md) links it. Any change that marks a milestone or gate held updates this page, the matching
claims-matrix rows, and the readiness boxes in the same change. A claim review is required
at every candidate SHA. A fresh agent that did not write the change makes it, reading the
documentation at that SHA
([ADR-0218](docs/decisions/0218-the-integrator-holds-a-milestone-on-retained-evidence-and-fresh-agents-stand-in-for-outside-readers.md)).
That review is weaker than one by an independent person, because the agent shares its
model's blind spots.
