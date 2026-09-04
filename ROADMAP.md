# Wizzy Roadmap

Sequencing rule: **design from programs inward.** Each version ships the spec + examples
first, implementation second, and no later phase begins until its gate is met. Nothing on
this roadmap silently overrides an accepted decision: records live in
[docs/decisions/](docs/decisions/), revisiting one requires new evidence and a superseding
record, and known contradictions awaiting that process are indexed by the syntax-lock
handoff.

## v0.1: Core language + tree-walking interpreter

**Step 1 (initial checkpoint held):** minimal spec ([docs/spec/](docs/spec/)) + example
corpus ([examples/v0.1/](examples/v0.1/)). Later accepted records reopened chapter and
corpus reconciliation; current status is tracked in the
[syntax-lock handoff](docs/research/syntax-lock-handoff-2026-08-26.md). The
[foundation audit](docs/research/audit-2026-08-26-foundations.md) remains the historical
evidence for the recovery checkpoint that preceded it.

**Step 2:** a Rust **tree-walking interpreter** over the typed AST that runs every program
in `examples/v0.1/`. (Interpreter first, VM later, see
[ADR-0011](docs/decisions/0011-interpreter-before-vm.md).) Built in phases, each gated
on the corpus:

- **Phase 0 (done)**: workspace (`crates/wizc` library + `crates/wzi` CLI), Salsa query
  spine, lossless mode-stack lexer (full lexical spec incl. interpolation, format specs,
  reserved-token fix-its), structured diagnostics + `--json`, `wzi check` (lexical),
  `wzi new`. Gate held: both example corpora lex clean under test.
  *The normal batch CLI and shared serve/LSP/MCP session now route through the
  persistent query spine. A no-op edit reuses every query; a stable-graph source edit
  re-runs lexing, parsing, lowering, and analysis only for that module, then re-runs
  the current whole-program checker once. Import-graph changes rebuild the affected
  session. Finer checker invalidation remains v0.3 tooling work.*
- **Phase 1 (done)**: resilient event-based recursive-descent + Pratt parser (newline
  significance, leading-dot continuation, whitespace-sensitive prefix ops) → lossless
  syntax tree + arena AST; `wzi check` reports syntax diagnostics. Gate held: every
  v0.1 example parses clean and the tree reconstructs its source byte-for-byte.
- **Phase 2 (behavior and safe-Rust representation gates held)**: name resolution + type inference (generics, closures with escape
  analysis, UFCS, labels/defaults, inout exclusivity), match exhaustiveness with
  witnesses, and the tree-walking interpreter (COW values, insertion-ordered maps,
  trapping Int arithmetic, Wizzy stack traces); project-local + `std.*` modules;
  `wzi run` and `wzi test`. Gate held: every v0.1 example runs against golden output
  and every corpus test block passes. The safe-Rust placeholder drains acyclic recursive
  values iteratively and represents List slices as O(1) shared windows with copy-on-write
  mutation. The final VM memory engine remains v0.2 work.
- **Phase 3 (done)**: `wzi fmt`, a Wadler/Lindig pretty-printer over the lossless
  syntax tree, one canonical style at 90 columns, comments and blank lines carried
  across, `--check` for CI. Gate held: the whole corpus is already canonical, formatting
  is idempotent, and formatting never changes a program's syntax tree.

Language surface at the original v0.1 checkpoint (the accepted ADR-0043–0068 tranche and
its exact current implementation status are indexed by the syntax-lock handoff):

- `let` / `var` bindings, value semantics, `inout` parameters + **inout paths**
  (`&xs[i]`, `&p.x`) and O(1) shared-window, value-semantic List slices (`xs[a..b]`)
- `Int` (64-bit, overflow traps), finite `Float` (f64; non-finite results trap), `Bool`,
  `String`
- Structs (call-syntax construction, ADR-0017), enums, **restricted generics** with derived
  operation-trait bounds and type-erased execution, all-or-none explicit
  `callee<T...>(...)` application, `Option`, `Result`
- Exact `snake_case`/`UpperCamel` naming, semantic cross-file/LSP rename, module filename
  migration, and struct construction shorthand, all shared through compiler queries
- Bare local/prelude enum variants with qualification-stable ambiguity and nullary
  value semantics; imported variants remain explicitly module-bound
- Control flow: `if`/`else` and `match` as expressions; `for`, `while`, and `loop` are one
  lowered mechanism with one spelling per intent and plain `break`/`continue` (ADR-0117)
- **UFCS**: an ordinary `a.f(b)` is `f(a, b)` when that is its sole viable interpretation;
  callable fields add ADR-0049's explicit ambiguity rule. There is no separate method
  concept; string `+` is removed (`+` is numeric only).
- `??` or-else, `?.` optional chaining, tuple assignment (ADR-0022); no `++`
- Optional argument labels, constant default values, top-level `let` constants; no
  operator overloading, and one name per first-parameter type
  ([ADR-0021](docs/decisions/0021-calls-and-constants.md),
  [ADR-0037](docs/decisions/0037-surface-forks.md) §2)
- Pattern matching with exhaustiveness checking
- `try` propagation, panics, `assert`
- Always-on `{}` string interpolation with format specs
- Modules: mandatory `import path as binding` for `std.*` and project-local modules,
  with `pub` exports; load paths and local bindings are distinct, and the old bare form
  carries a machine-applicable migration
- `uses` effect clauses parsed (enforcement landed with v0.2)
- Test blocks (`test "name" { ... }`) + `wzi test`
- CLI: `wzi run`, `wzi check`, `wzi test`, `wzi fmt`
- Diagnostics that are structured data first, rendered text second

Memory in v0.1 remains a safe-Rust `Rc` placeholder behind the internal `Value`/`Heap`
boundary (see [docs/design/memory.md](docs/design/memory.md)). Recursive payloads use eager,
explicit-worklist destruction, and `WzList` slices share storage in O(1) before copy-on-write
mutation. Raw refcount headers, dead-object pointer reversal, deferred frees, RC
insertion/elision, and reuse remain v0.2 VM-engine work.

**Exit gate:** every `examples/v0.1/` program runs; `wzi fmt` is idempotent on the corpus.

## v0.2: Engine + honesty

- **Bytecode VM (done)**: register-based, one dispatch loop over an explicit frame
  stack (guest frames are data, which is what green threads will need), opcodes
  specialised by static type at compile time (`AddInt` vs `AddFloat`), the same
  `Value`/`Heap` underneath, and one shared builtin implementation. It is the default
  backend for `wzi run` and `wzi test`; `--tree-walk` selects the reference one.
  It was measured at roughly 2.1x the tree-walker on call- and arithmetic-heavy code
  before any memory-engine work; that reading has no retained record, so it is a
  historical note rather than a claim anyone can reproduce. The retained performance
  evidence is the native tier's, in
  [benchmarks/memory/RESULTS.md](benchmarks/memory/RESULTS.md).
  Gate held by a **differential test**: every corpus program and
  test block in the shared non-concurrent subset, plus eighteen semantics probes, must
  produce byte-identical output on both backends, including the text and stack trace of
  every panic. VM-only structured concurrency is outside that overlap; the tree walker
  refuses it explicitly.
- **Memory engine and native performance tier (performance and conformance gates held)**:
  WIR-M owns
  explicit duplicate, borrow, transfer, and CFG-edge release operations; raw non-atomic
  headers, immortal literal strings, COW uniqueness, exact-type same-frame reuse, and
  budgeted per-green-thread deferred destruction on scheduler ticks are implemented and
  counter-tested. Task finalization used to drain its remaining queue in one synchronous
  step, outside the accepted per-turn bound; it now hands that queue to the scheduler,
  which retires it at the same budget on each park and each retirement. VM teardown is
  the one place that still drains whole, because no turn remains to charge, and it is
  skipped while any task is registered, so a machine leaving early cannot pay another
  program's bill mid-run. `unbudgeted_drained` counts what teardown pays. The benchmark
  gate does not measure this: none of its seven workloads retires a thread that still
  holds deferred work while others run, so its deferred counters are unchanged by the
  repair. The evidence is `a_retiring_task_hands_its_drops_to_the_scheduler` in
  `crates/wizc/tests/memory.rs`
  ([readiness audit](docs/research/self-hosting-readiness-2026-09-01.md)). Targeted nightly
  Miri tests hold the raw allocator, reuse, and deferred paths. Representation-specialized
  slots, borrowed
  projections, typed loop/immediate operations, reusable payload storage, active-frame
  pooling, and heap-object-only deferred budgets materially reduce the first measurements,
  while the historical allocation-free bytecode baseline still missed native Go by
  hundreds of times. ADR-0086 kept optimized RC and brought the general Cranelift tier
  forward. General native loops and direct recursive calls now preserve scheduler turns,
  traps, fallback, and exact tracked-memory behavior. A five-sample seven-workload
  schema-3 source-bound comparison holds every row within 1.5× Go, and the runner
  mechanically refuses
  any reachable loop or recursive hot path that would cross the generic VM boundary. The
  retained record carries all raw samples, executable and toolchain identities, and source
  hashes. Native aggregate arenas remain VM-state-local while one ownership-released
  high-water buffer is reused by the compiled program
  ([ADR-0107](docs/decisions/0107-native-optimization-follows-pointwise-proofs-and-ownership.md),
  [performance record](benchmarks/memory/RESULTS.md)).
- **Dial-3 authority and full capture model (done)**: rank-1 inference over the call graph
  (transitive, fixpointed through recursion, implicitly polymorphic in `fn`-typed
  parameters); private `uses` clauses checked in both directions and public clauses held
  as canonical authority ceilings, with machine-applicable fixes;
  `effect <path>` declarations, so the compiler hard-codes no effect list; canonical
  sorted-and-rolled-up rendering shared by `wzi fmt` and `wzi fix`; `wzi effects`;
  `std.time` and `std.random` added with their namespaces. The `uses`-line **merge
  driver** ships too (`wzi merge`): it resolves a conflict only when the two sides differ
  nowhere but their clauses. Its base-aware set merge preserves removals, combines
  private additions, and refuses to invent divergent public compatibility headroom
  ([ADR-0103](docs/decisions/0103-uses-merge-is-base-aware.md)). Nominal
  module-owned identities, visibility, provenance, forwarding positions, cleanup type
  positions, behavior facets, and unknown/top now form one summary spine. Stored
  structural callables deliberately lose authority precision; effect rows in stored
  function types and capability values belong to the next language phase.
- **Six operation traits and ordering keys (done)** ([ADR-0024](docs/decisions/0024-derived-traits.md),
  [ADR-0071](docs/decisions/0071-identity-payloads-require-data.md),
  [ADR-0069](docs/decisions/0069-float-order-agrees-with-equality.md),
  [spec/10](docs/spec/10-traits.md)): `Show`, `Eq`, `Ord`, `Hash`, `Data`, and `Copy` are derived
  structurally and never written by hand; bounds (`<T: Ord>`, `<K: Hash, V>`,
  `<T: Show + Eq>`) are the only trait syntax, checked wherever a generic is used;
  interpolation is `Show`-checked; map keys widen to any `Hash` type; `sort` joins the
  `List` surface with finite numeric order on `Float`; `Desc` and stable `sort_by_key`
  implement ADR-0077's reversed-key and exactly-once callback law. `Copy` supplies the
  structural move/capture boundary from ADR-0082. User-defined traits are deferred until
  the corpus needs them, and will not be `trait`/`impl` blocks.
- **Structured concurrency and runtime law (done on the VM)** ([ADR-0005](docs/decisions/0005-colorless-concurrency.md),
  [spec/11](docs/spec/11-concurrency.md)): green threads on the VM with **fuel-based
  preemption** counted at call entries and loop back-edges; `spawn` + `scope` where a
  scope waits for every task it started on every exit path: end of block, `return`,
  `break`, `continue`, panic; `Task<T>.join()`; `Channel<T>` with rendezvous (capacity 0)
  and buffered sends, `close`, and `receive` reading `None` once drained; Trio failure
  semantics (the first child failure cancels its siblings and propagates outward) with
  **level-triggered** cancellation that reaches a thread which never blocks. Scheduling
  is single-threaded and *schedule*-deterministic, so concurrent programs have golden
  output, a property of this scheduler, not a language guarantee, and not the stronger
  schedule-*independence* a `deterministic` scope buys
  ([spec/11](docs/spec/11-concurrency.md)).
  The host-stack edge is **closed**: `map` and `filter` are Wizzy source in the prelude,
  on `List` and on `Option` alike, so a callback that blocks parks like anything else and
  their effect rows fall out of ordinary inference. No builtin calls back into Wizzy.
  Identity-owned messages and task results require `Data`, so the shared `Channel<T>`
  surface cannot close an RC cycle
  ([ADR-0071](docs/decisions/0071-identity-payloads-require-data.md)). Observable
  cancellation, structural shielded cleanup, suspension/termination facets,
  `scope deterministic`, and production/simulation/replay driver strategies are held.
  Tree-walker concurrency remains deliberately absent: concurrency is a VM facility,
  while both backends share the driver and sequential host-effect mapping. Deadlock is a
  runtime all-blocked error; the language offers no static liveness guarantee.
- **Structural resource ownership and one unwind (done)**
  ([ADR-0015](docs/decisions/0015-object-model.md) §resources,
  [ADR-0082](docs/decisions/0082-linearity-is-structural.md),
  [spec/12](docs/spec/12-resources.md)): structural moves, use-after-move diagnostics,
  branch agreement, `inout` borrowing, partial moves/reassembly, consuming iteration,
  derived reverse-order cleanup, normal-end cleanup, and the shared
  panic/cancellation/termination unwind machine ship. Cleanup failures are suppressed
  without skipping later cleanup. `Task` and `Channel` payloads require `Data`; no
  `Option`/`Result` checker exceptions exist in the language law.
- **Mutating List iteration (done)**
  ([ADR-0106](docs/decisions/0106-mutating-iteration-is-an-exclusive-element-projection.md),
  [spec/04](docs/spec/04-expressions-and-control-flow.md)): `for inout x in &place`
  evaluates one mutable List place and length, takes each element into a nonescaping
  mutable binder, and writes it back on normal loop/function control. Resolved-storage
  exclusivity keeps the internal hole unobservable while allowing disjoint sibling
  fields; structural unwind owns a taken resource element on panic, cancellation, or
  termination. Tree-walker/VM differential fixtures cover nested paths and loops, COW
  snapshots, every normal exit, `try` propagation, and abnormal resource cleanup.
- **Compiler query API (done)** ([design/compiler-architecture.md](docs/design/compiler-architecture.md),
  [design/tooling.md](docs/design/tooling.md)): `wizc::api::Session` answers
  `diagnostics`, `typeAt`, `expectedType`, `allowedEffects`, `symbols`, `hover`,
  `definition`, `effects`, `format` and `explain`. Three frontends use that query engine:
  `wzi serve` is a JSON object per line; `wzi mcp` exposes the same catalogue through a
  tool list generated from their shared dispatch table; and `wzi lsp` maps diagnostics,
  hover, go-to-definition, completion, formatting, and its other supported editor
  operations into the engine. `wzi explain <code>` carries the long-form answer for the
  codes a
  newcomer trips over, gated by a test that every explained code is one the compiler
  still emits, and `wzi check --format sarif` emits SARIF 2.1.0 for code scanning.
  `expectedType` answers **between tokens** on recovered expression paths too: the
  question is what a value written here would have to be, which is what a `???` written
  here would be, so that is what is asked: the cursor is a hole. `fits` answers at those
  positions on the same footing. A bare missing right-hand side still recovers as `Unit`
  before the query layer and cannot offer `fits`; the retained unfinished-program
  fixture records that general parser-recovery work.
  Decided and not taken: `possible_tokens` and the rest of the decoding-side queries pay
  off only inside an inference server's loop, which Wizzy does not own
  ([ADR-0029](docs/decisions/0029-marked-core.md)).

**Exit gate:** memory benchmarks within ~1.5x of Go on the churn suite; all v0.1 examples
plus the concurrency/resource examples from `examples/future/` promoted and passing.

The promotion half is **done**: the concurrency and resource sketches left
`examples/future/` for [examples/v0.2/concurrency.wzi](examples/v0.2/concurrency.wzi)
and [examples/v0.2/resources.wzi](examples/v0.2/resources.wzi), which run, format,
check, pass their test blocks, and match golden output.

The churn half is where the engine's first piece landed. What
[memory.md](docs/design/memory.md) predicted was exactly what happened: with no borrow
inference, reading a collection out of its place to pass it `inout` bumped its refcount,
so every `xs.push(x)` copied and accumulation was quadratic. `inout` now compiles as the
**ownership threading** that document specifies: `f(&x)` is `x = f(x_owned)`, the value
moves out of its place and the writeback fills the hole, and writing through a place
(`xs[i] = v`, `rows[0].push(i)`, `m[k] = v`) threads the same way through the design's
uniquify-chain. Accumulation is linear:

| Workload (release, 40k iterations) | Before | After |
| --- | --- | --- |
| `xs.push(i)` | 4393 ms | 39 ms |
| `xs[i] = v` | 7628 ms | 48 ms |
| map insert + struct `inout` + nested list | 17910 ms | 58 ms |

The tree-walker moves too, now. What [memory.md](docs/design/memory.md) rules out there
is *reuse analysis and borrow inference* (IR-level optimizations that belong in the VM
compiler) and this is neither: `f(&x)` is a move by
[ADR-0003](docs/decisions/0003-value-semantics-inout.md), so the evaluator takes the
value out of its place rather than reading a copy beside it. Reading it out was the bug.
It left the slot holding a second reference, so `Rc::make_mut` copied every time and the
copy-on-write behaviour memory.md asks this placeholder to make real from day one was
not real at all. 200k pushes went from 3m0.6s to 0.26s, and the differential gate, which
runs every shared non-concurrent corpus program on both backends and separately checks
explicit tree-walker refusal plus VM execution for concurrency, is no longer the slowest
thing in the suite.

The first comparison failed honestly: the published VM medians were 26×–790× Go even
where counters proved no hot-loop allocation or near-total reuse. That evidence moved
the already-designed Cranelift backend before packaging in ADR-0086. The resulting native
tier was reported at 0.288×–1.450× Go across seven rows, with matching checksums, balanced
counters, and a general control-flow/call-graph verifier rejecting generic VM operations
inside reachable loops or recursive cycles. That historical record was not reproducible.
The source-bound reruns retain every sample, executable and source identity, and
toolchain version in schema 3. The current record is
[gate-2026-09-02.json](benchmarks/memory/gate-2026-09-02.json): five samples, all seven
rows at 0.226×–1.284× Go, taken from a clean tree at commit `12e1564`. That closed the
v0.2 churn half before packaging ([results](benchmarks/memory/RESULTS.md)).

`wzi explain-memory` is **shipped**, and reports what the engine decides today rather
than what it will decide: every place that is ownership-threaded instead of copied, what
it was handed to, and how many hops of a path a write uniquifies. Its engine footer names
the emitted last-use releases, raw headers, same-frame reuse, and green-thread deferred
drain; dynamic totals are exposed by `wizc::memory::runtime_counters`.

## v0.3: Authority + reach (package boundary)

- **Pre-package foundation (held)**: ADR-0081/0082 opaque representation, structural
  `Copy`/linearity, and one unwind; ADR-0080 nominal capture summaries; ADR-0083's shared
  production/simulation/replay driver and deterministic scopes; ADR-0085's closed Core
  relation and executable rule index. The generated prelude inventory is the exact
  compiler-owned standard surface. This is the completed boundary before packaging and
  the outer library ring begin.
- **Capability runtime (root bootstrap held; attenuation next)**: `fn main(caps: Caps)`
  receives a compiler-owned `pub opaque` root capability that no program can construct,
  minted by the launch that authorized the run and carried through ordinary parameter
  machinery on the tree walker, the bytecode VM, and native execution. What it stands for
  is the exact ground effects the checked entry needs and the flags covered
  ([ADR-0123](docs/decisions/0123-a-root-grant-is-what-was-checked-and-permitted.md)), so
  `--allow fs` on a program that reads leaves no `fs.write` behind it, and handing it over
  is launch input rather than a driver operation: no trace event, no entropy, identical
  under replay. The **launch flags were already built**: `wzi run --allow io --allow
  fs.read` and `--deny-all` shrink what a program may do, checked before `main` runs and
  exhaustive because effects are checked. Still unbuilt above the root: attenuation
  (`caps.fs.read_only(path)`), capability-taking standard-library operations, and the
  *scoped* grant, which is still refused rather than widened because narrowing to one
  target is an attenuation operation that does not exist (see
  [docs/design/authority.md](docs/design/authority.md)). Portable bytecode v1 refuses the
  capability entry outright rather than erasing its parameter; `fn main()` is unchanged and
  the v0.1/v0.2 corpus stays ambient. A test body cannot obtain a root, because test blocks
  take no arguments and nothing constructs a `Caps`, so `wzi test` narrowing stays a
  preflight over ambient authority
- **Package manifests auto-derived from capture summaries**: `wzi capabilities` is built in
  both halves (what running it can do, what its public API can cause, each effect naming
  where it comes from), with full-authority-equivalent effects called out rather than
  listed as peers. Its compiler inputs are now nominal and complete. Install-time
  approval diffs and self-packaging start at the package-system phase.
- **WebAssembly backend** (not started). CI compiles `wizc` for
  `wasm32-unknown-unknown` with warnings denied, so target-specific dead code is caught
  as it appears and the backend has a clean place to start. That is a compile target,
  not a backend: nothing emits or executes Wasm today, and the executable Wasm smoke row
  of the memory gate is still outstanding
  ([benchmarks/memory/README.md](benchmarks/memory/README.md))
- **AI compiler API (early; the queries below ship, partial-program compilation does not)**
  ([spec/04](docs/spec/04-expressions-and-control-flow.md),
  [design/compiler-architecture.md](docs/design/compiler-architecture.md)): typed holes
  (`???`) check as the type that belongs there, warn rather than error, never cascade,
  exempt their function's `uses` clause from checking, and trap identically on both
  backends when reached; `holes` and `fits` rank what would fill one (what already has
  the type, then what would after a call) and drop any candidate whose effects the
  enclosing clause does not allow. `expected_type(position)` and
  `allowed_effects(position)` shipped with the query API, and `context_for(hole)` joins
  them ([ADR-0029](docs/decisions/0029-marked-core.md)). Still open here:
  partial-program compilation (running *around* a hole rather than trapping at it),
  which is the marked calculus taken all the way to execution.
- **Effect rows in function types** (`fn() -> T uses net`), so an effectful function
  value can be stored or returned, the rank-1 boundary v0.2 draws. Rows are ordered by
  set inclusion, and that is the only subtyping in the language
  ([ADR-0037](docs/decisions/0037-surface-forks.md) §4)
- **Actors** for isolated shared state; `Shared<T>`, **acyclic by type**: no weak
  references, no cycle detector, no cycle collector, ever
  ([ADR-0032](docs/decisions/0032-shared-acyclic.md))
- Tagged strings (`sql"..."`, `html"..."`) are **not** in this tranche. The feature
  stands and the guarantee is decided, but ADR-0064 struck the protocol a tag receives
  and recorded no replacement, and the shape that can carry a typed value needs
  user-written trait implementations, which ADR-0024 defers until the corpus asks for
  them. The lexical form is **not** reserved, and does not need to be: `sql"..."` is
  refused today as an unknown name beside a string, and giving a rejected form meaning
  later takes nothing from anyone
  ([ADR-0122](docs/decisions/0122-the-freeze-covers-what-compiles.md))
  ([sketch](examples/future/tagged_strings.wzi)).

**Exit gate:** a sandboxed third-party package can be installed, capability-audited, and
run with attenuated authority end-to-end. The prerequisite Core half already satisfies
[ADR-0085](docs/decisions/0085-the-core-gate-is-an-executable-relation.md); capability
values and packaging remain the unheld half of the v0.3 gate.

## v0.4+: Self-hosting and reproducibility

- Self-hosted lexer → parser → full compiler (`wzi build compiler.wzi`; A builds B builds
  C, B ≡ C). **Gated on both the memory model and syntax being closed and stable through
  one full version**, not on a calendar: a compiler written on shifting aliasing or syntax
  rules gets rewritten. The memory half is closed: the deferred-drop path now conforms to
  ADR-0018. The syntax half is not, and it is not closed by waiting either. Syntax moved
  during v0.2, so the stability interval starts from the last accepted surface change and
  has to run through a whole version. Removing a spelling the language never accepted does
  not restart it ([ADR-0118](docs/decisions/0118-unreleased-migrations-close-with-their-spelling.md));
  accepting or changing one does.
- Reproducible builds
- Deferred until here or later: sized/unsigned integer types (FFI milestone), C FFI,
  refinement/contract checking, and metaprogramming (typed derives first). Regions are the
  researched growth path only if a concrete shared-graph program justifies superseding
  ADR-0032; a cycle collector remains refused.

## Theory track (parallel to all versions, ADR-0023, sequenced by ADR-0042)

**The calculus is the gate; no theorem is** ([ADR-0042](docs/decisions/0042-theory-sequencing.md),
[ADR-0085](docs/decisions/0085-the-core-gate-is-an-executable-relation.md),
[docs/design/formal.md](docs/design/formal.md)). The old rule (each theorem lands before
or with its feature) is superseded, because it was unmeetable as written: a theorem is
about an artifact, and the artifact did not exist. The closed relation and executable
index now exist ([docs/formal/core.md](docs/formal/core.md)). T1–T7 are `specified`;
nothing is `argued` or `mechanized`.

- **Gates v0.3: Wizzy Core executable relation (held)**
  ([docs/formal/core.md](docs/formal/core.md)).
  Syntax, typing with capture-set effects, call-by-value-result for `inout`, exclusivity,
  linearity for resources, a fuel-metered concurrent semantics, marks, and the mode
  vocabulary, covering what has *shipped*. No proof assistant was required
- **Then, in track order, gating nothing**: proofs of T1 type soundness, T2
  authority/capture soundness, T3/T4 value semantics and exclusivity, T5 race freedom,
  T6 production preemption, and T7 scope/termination quiescence. All six rows are
  `specified`; none is `argued` or `mechanized`
- **Every guarantee names its evidence class where it is claimed**: `specified`,
  `argued`, `mechanized`, `assumed`. This is the check that replaces the release gate: it
  fires on every sentence rather than once a version, and `mechanized` can be verified
  against the repository in one command
- **Fuel scheduling**: the production FIFO bound is `specified` as T6; a proof and broader
  latency/starvation analysis remain unwritten
- **v0.3**: manifest-soundness theorem (derived capability categories are conservative
  over-approximations; capture tracking graduates scopes)
- Imported, not re-proven: Perceus garbage-freedom, drop-guided reuse, TRMC (the Koka
  line's published proofs cover the algorithms we specified)

Six more joined on 2026-08-24, when the last sixteen open forks were decided
([ADRs 0026–0037](docs/decisions/README.md)). Each looks like a first: the
published prior art stops one step short, or no prior art was found. None gates a
release; one is deliberately a race.

**Provenance, stated once for the whole table.** The absences below were established by a
web-research pass on 2026-08-23/24, not by a human search of the venues that would carry
the work. A keyword pass is good at finding prior art and poor at proving its absence, so
each row reads *no treatment was found*, not *none exists*, and the claims share a fate,
since one refutation costs the reader confidence in the other five. Any row promoted to
an unqualified first carries the search that justifies it.

A second pass on 2026-09-03 found treatment for two of them and narrowed both rows to what
is actually open ([alignment-2026-09-03.md](docs/research/alignment-2026-09-03.md)). That
is the mechanism working, not a failure of it: an absence claim decays, and this table is
where the decay has to be recorded.

| Theorem | Why it is open | Decided in |
| --- | --- | --- |
| **Information-flow theorem** over the labeled-value core | authority capture is separate from value/PC labels; the theorem remains track work and is not yet `specified` | [ADR-0084](docs/decisions/0084-information-flow-is-not-authority.md) |
| **Totality**: marking succeeds on every parse tree, effect rows included | the recipe is mechanized for types (Hazel, POPL 2024). Gradual *effects* are older than that (A Theory of Gradual Effect Systems, ICFP 2014; JFP 26, 2016), so what is open is not gradualizing effects but marking them **totally**: no parse tree left meaningless | [ADR-0029](docs/decisions/0029-marked-core.md) |
| **Incremental ≡ batch** for the query spine, marks included | from-scratch consistency is proved for an incremental calculus (Incremental Computation with Names, OOPSLA 2015), so the theorem class is settled. What is open is the same property over a *marked* core, where the incremental result must agree with the batch result about the marks too | [ADR-0029](docs/decisions/0029-marked-core.md) |
| **Nursery semantics**: quiescence, error groups, shielded cleanup | Trio-style structured concurrency has *never* been formalized by anyone | [ADR-0031](docs/decisions/0031-liveness.md) |
| **Acyclicity**: `Data` holding transitively at every identity-owned payload ⇒ every heap is a DAG ⇒ RC is complete | the load-bearing lemma under the no-GC identity, now closed at every identity-owned payload by `Data` | [ADR-0032](docs/decisions/0032-shared-acyclic.md), [ADR-0071](docs/decisions/0071-identity-payloads-require-data.md) |
| **Simulation adequacy**: the test scheduler explores real schedules | no mechanized link exists between any simulator and a real runtime | [ADR-0030](docs/decisions/0030-deterministic-simulation.md) |

## What the 2026-08-24 decisions schedule

Sixteen open forks were decided at once ([ADRs 0026–0037](docs/decisions/README.md)).
Most were about *what Wizzy is*; these are the ones that add work, in the order they
become expensive to delay.

**Landed already**: first-parameter overloading ([ADR-0037](docs/decisions/0037-surface-forks.md) §2),
which closed the last host-stack edge and let a module hold more than one resource; `pub`
clause headroom ([ADR-0034](docs/decisions/0034-effect-versioning.md)); the grammar
reservations for `query`, `where`, `requires`, `ensures`, `spec`, `fip` and `component`;
**effect marks**, so a wrong `uses` clause no longer stops `wzi effects` or the manifest
([ADR-0029](docs/decisions/0029-marked-core.md)); and **`context_for(hole)`**, which
answers with the expected type, the scope, and the semantically related definitions.

**Pre-package foundation (held)**

- `scope deterministic`, full capture/role checking, and one production/simulation/replay
  runtime driver ([ADR-0083](docs/decisions/0083-one-runtime-driver.md))
- `Copy`, structural linearity, and one re-entrant unwind protocol
  ([ADR-0082](docs/decisions/0082-linearity-is-structural.md))
- Exact standard-library determinism requirements and a generated prelude inventory
- A closed executable Core relation and rule/surface/property index

**Pre-package performance implementation and measured gate (held)**

- General Cranelift lowering over the same WIR-M, VM/native differential coverage, and
  the 1.5× Go churn gate. The retained five-sample schema-3 record
  [gate-2026-09-02.json](benchmarks/memory/gate-2026-09-02.json) holds all seven rows
  ([ADR-0086](docs/decisions/0086-native-execution-holds-the-performance-gate.md),
  [results](benchmarks/memory/RESULTS.md)).

**Pre-package engine tranche (held: cleanup-slot unification)**

- VM and interpreter cleanup now consume each slot through one ownership discipline,
  so a second cleanup cannot silently re-close the same value. Statement-boundary traps
  unwind before host control returns, and differential and counter fixtures hold
  ([readiness record](docs/research/pre-bootstrap-readiness-2026-08-29.md)).

The held cursor-as-hole Salsa routing remains a tooling optimization, not language foundation.
Per-value information-flow inference waits for its normative chapter and for capability
sources/sinks; ADR-0084 explicitly forbids treating authority as flow evidence.

**What the 2026-08-24 corpus review added** ([docs/review-2026-08-24.md](docs/research/review-2026-08-24.md))

A review of the decision corpus against the code implementing it opened five forks. All
five were decided the same day; what follows is the work they schedule, not the questions.

- **The generated corpus harness** ([ADR-0041](docs/decisions/0041-evidence-source.md)):
  agents write Wizzy against the spec and the compiler's own queries with no examples in
  context, every case in the backends' shared supported subset runs on both, and what fails
  is triaged into a compiler bug, a diagnostic that did not teach, or *the language made
  this hard to say*. Only the third reopens a decision. It is v0.2 work because the exit
  gate is the first
  interpretation of [ADR-0016](docs/decisions/0016-corpus-split-and-gates.md) with real
  weight, and it should not be the first one made with no evidence behind it
- `wzi fix` stops writing inferred clauses, and hover, `wzi effects` and the doc renderer
  become the normative place to read them
  ([ADR-0038](docs/decisions/0038-signature-disclosure.md))

**v0.3**

- Effect-aware semver and `diff_certificate` ([ADR-0034](docs/decisions/0034-effect-versioning.md)):
  weeks of tooling, and the cheapest first-mover claim in the design. The manifest, the
  registry listing and the install diff carry **declared beside inferred**, the way
  `wzi effects` already does: a `pub` clause is a promise, and headroom nobody can see is
  headroom every author takes. ADR-0034 waits for the ecosystem to show that habit before
  reacting; showing both sets costs nothing and does not need a registry to exist first
- The component boundary ([ADR-0026](docs/decisions/0026-interop-components.md)), which
  is also the Wasm backend: a Wizzy program *is* a component
- `Json` as an additional derived trait ([ADR-0027](docs/decisions/0027-serialization.md))
- The standard library's outer ring ([ADR-0028](docs/decisions/0028-stdlib-scope.md)),
  each minting capability shipping with its simulated twin. It brings the secure random
  source `std.random` is not, as a named neighbour under its own effect, so a manifest
  tells a replayable draw from a secret; it lands before `net` does, because the first
  network service will need a session token and must not reach for the replayable name
  ([prelude inventory](docs/spec/prelude-inventory.md))
- Flow-label inference, and `declassify` as a capability, inferred and displayed, written
  into source only when asserted ([ADR-0038](docs/decisions/0038-signature-disclosure.md))
- `Shared<T>`, acyclic by type; `fip` inferred and displayed, checked identically on every
  backend ([ADR-0040](docs/decisions/0040-fip-compatibility.md)), and
  `interface_diff` widened from effect-breaking to clause-breaking so every public clause
  carries the compatibility rule
- `error[ambient-across-boundary]`: a `pub` item in an imported package may not reach
  ambient authority ([ADR-0039](docs/decisions/0039-ambient-boundary.md)), with a
  capability-passing program promoted out of `examples/future/` into the running corpus the
  day the capability runtime lands

**Post-0.1, decided and scheduled later**: `query fn` and `Source<T>`
([ADR-0035](docs/decisions/0035-query-fn.md)); the verification dial's e-graph notch
([ADR-0036](docs/decisions/0036-verification-dial.md)); the tagged-string protocol, only
after user-written trait implementations or a typed dynamic value can carry non-scalar
holes without flattening them ([ADR-0064](docs/decisions/0064-tag-protocol-deferred.md)).

## Explicit non-goals

Unchanged from the vision: not a C replacement for kernels; no dependent types,
quantifiers, or proof authoring, [ADR-0036](docs/decisions/0036-verification-dial.md)
draws the line at decidable quantifier-free refinements, and everything past it stays
out; no mandatory AI anywhere in the toolchain; an LLM is never required to parse,
compile, or run Wizzy. Determinism is a *scoped goal*: reproducible builds remain a v0.4
gate, while the current scheduler is reproducible under controlled inputs. Runtime
behavior may vary through declared host effects (including I/O, filesystem, environment,
time, randomness, network, and host behavior) and through concurrency.
