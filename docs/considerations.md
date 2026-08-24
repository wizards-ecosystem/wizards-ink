# Open Considerations

Design forks identified but **not yet decided**. Each resolves via an ADR
([CONTRIBUTING.md](../CONTRIBUTING.md)); nothing here is law. These are recorded so they
get decided deliberately, not by default.

Two groups. Sections 1–3 are the unglamorous table stakes new languages die of silently
while polishing headline features; their priority order is a recommendation — interop
first, because it constrains design that is still soft; the other two can wait for the
MVP milestone. Sections 4–11 are frontier forks from the deep-research pass of
2026-08-24 (six independent web-research agents with adversarial briefs, method as in
[research/README.md](research/README.md); every citation verified against live
sources, and every claimed absence of prior art verified by targeted search). They are
ordered by *when they constrain design*, not by ambition. The final section records
researched ideas deliberately set aside, with kill reasons, so they are not silently
re-litigated.

## 1. Interop and ecosystem bootstrap

**The gap.** FFI appears operationally — dirty scheduling budgets
([concurrency.md](design/concurrency.md)), `caps.unsafe` gating and ⊤-authority
manifests ([authority.md](design/authority.md)) — so the *safety* treatment is decided.
No ADR decides the interop *strategy*: the mechanism, the marshaling rules, or the
ecosystem bootstrap.

**Why it matters.** Day one, Wizzy has zero libraries. Every surviving young language
answered "how do I get TLS, SQLite, a JSON parser, before my ecosystem exists?" by
leaning on a host: Gleam on Erlang's packages, Mojo on Python's, Zig on C's. Wizzy has
no decided answer, and it is the most existential open question in the design.

**What the ADR must decide.**

- The host ecosystem(s) and mechanism: C ABI, Rust crates (stage-0 is already Rust —
  the natural first host), Wasm components, or some ordered combination.
- The boundary semantics: what a foreign pointer means under value semantics; how
  RC/reuse analysis ([memory.md](design/memory.md)) interacts with foreign ownership;
  whether extern functions declare effects or default to ⊤.
- How capability wrapping works in practice: the pattern by which a raw foreign binding
  becomes an ordinary capability-taking Wizzy API.
- What the corpus gate is: an acceptance example that calls foreign code.

**Timing.** Before the v0.2/v0.3 design hardens. Capability-safe FFI is much easier to
design in than bolt on; deciding late risks either an authority hole or a boundary so
hostile nobody wraps anything. Note that FFI is also the boundary of every guarantee in
sections 5 and 8 — the simulation and flow theorems stop where foreign code starts,
which raises the stakes of this decision further.

## 2. Serialization and derivation

**The gap.** `Eq`/`Ord`/`Hash` are compiler-derived structurally
([spec/03](spec/03-types.md), [spec/04](spec/04-expressions-and-control-flow.md)) and
`Show` arrives in v0.2 ([spec/08](spec/08-strings.md)). There are deliberately no
macros anywhere in the design. That combination means serde-class serialization must be
a built-in compiler capability — user code cannot generate it — and no ADR decides it.

**Why it matters.** "Parse this JSON into a struct in one line" is the first thing every
application developer tries. Rust was not usable for applications until serde; Go's
`encoding/json` shipped in the box. A language aimed at simple application code cannot
make this a library problem it has no macro system to solve.

**What the ADR must decide.**

- Which formats ship in the box (JSON at minimum) and which are out of scope.
- The derivation mechanism: automatic and structural like `Eq`, or opt-in per type —
  and how a type customizes field names, skips fields, or handles unknown ones.
- The failure model: parse errors as ordinary `Result` + `try`, with diagnostics good
  enough to name the offending path.
- The schema-evolution stance: what happens when data and type drift.

**Interactions.** The no-macro stance (simplicity, [ADR-0020](decisions/0020-simplicity-triple.md))
is what forces this into the compiler; tagged strings ([ADR-0006](decisions/0006-string-interpolation.md))
may cover the *producing* side; generation-time queries ([ADR-0023](decisions/0023-theory-first.md))
could expose derived shapes to tools.

## 3. Standard library scope

**The gap.** The stdlib is load-bearing in decided designs — effectful primitives mint
capabilities ([authority.md](design/authority.md)), `ambient` sugar lives there, the
corpus implies collections/strings/fs — but no ADR decides its scope, its inclusion
bar, or its compatibility policy.

**Why it matters.** Batteries-included vs. minimal is a strategic fork, not an
accumulation of accidents. Go won real adoption partly on `net/http` in the box. The
decision also gates the other two considerations: the smaller the stdlib, the more
urgent interop; the stdlib is where built-in serialization would live.

**What the ADR must decide.**

- The inventory per milestone (v0.1 → v0.3): collections, strings, fs, net, time,
  random are implied by the effect set — what else, and what is explicitly *not*
  coming (GUI? regex? dates beyond timestamps?).
- The inclusion bar: what earns a place in the box vs. waiting for the ecosystem.
- The evolution policy: how stdlib API breaks are versioned relative to the language.
- Whether the stdlib is the *only* capability-minting layer, making its audit surface
  the trusted computing base of the authority model.

---

**The frontier entries.** Wizzy's committed base — capture-set effects, mode-framed RC
memory, the Lean theory track, generation-time queries
([ADR-0023](decisions/0023-theory-first.md)) — *was* the 2025-26 frontier. The entries
below are what verifiably lies past it. In every case either the published prior art
stops one step short of Wizzy's combination, or the absence of prior art was itself
verified by search. The common thread: each is disproportionately cheap for Wizzy
because a committed pillar already carries most of the weight — and several are
first-mover theorem slots that are open now and will not stay open.

## 4. Total semantics for partial programs, and the second-generation AI queries

**The gap.** The resilient parser (built) makes every text a syntax tree, and the
theory track already borrows Hazel's error nodes ([formal.md](design/formal.md)). No
decision covers how far totality goes: whether *typing* is total — every partial or
ill-typed program has a well-defined typed meaning — whether the incremental query
spine is proven consistent with batch checking, and what the second layer of the
generation-time query API is.

**The verified frontier.** The recipe is award-winning and mechanized: total type-error
localization via marked calculi (POPL 2024 distinguished paper, Agda-mechanized, in
production in Hazel — <https://dl.acm.org/doi/10.1145/3632910>) and incremental marking
proven equivalent to from-scratch analysis (OOPSLA 2025 distinguished paper —
<https://dl.acm.org/doi/10.1145/3763117>). Two absences verified: nobody has extended
marking to *effects* (a mis-used capability as a mark in the capture set), and
Salsa-style query engines have **no formal treatment** — no language proves its
production incremental checker equal to its batch checker. On the decoding side the
frontier moved past the committed PLDI-2025 line: programmable *semantic* constraints
via coinductive prefix realizability (ChopChop, POPL 2026 —
<https://dl.acm.org/doi/10.1145/3776708>), asynchronous checking with
checkpoint-and-rollback (Hydra — <https://arxiv.org/abs/2605.15238>, ~70% latency/token
reduction over post-hoc repair), and a sharp negative result: naive constraint masking
measurably degrades model reasoning (EMNLP 2024 —
<https://aclanthology.org/2024.emnlp-industry.91/>; fixed by interleaving free
reasoning with constrained emission, CRANE — <https://arxiv.org/abs/2502.09061>).
The context side has its own verified result: supplying a hole's expected type, typing
context, and *semantically* local (not lexically local) definitions measurably beats
plain retrieval (ChatLSP, OOPSLA 2024 — <https://dl.acm.org/doi/10.1145/3689728>) — so
context assembly is itself a compiler query, not a client concern. Constraint
infrastructure is now commodity (XGrammar in vLLM/SGLang); the scarce asset
is the language-side oracle — which is Wizzy's bet.

**Why it matters.** Totality is what makes every committed query trustworthy: a
generation-time query over a marked program is *never* "analysis unavailable," for AI
agents and structure editors alike, and errors become provenance-carrying values
instead of walls. The two vacant theorems — marked capture sets, and incremental ≡
batch for a Salsa-style architecture — are both claimable and both compound into
everything downstream (merge validation, diff certificates, checkpointed decoding).

**What the ADR must decide.**

- Whether Wizzy Core is a marked calculus outright, with a mechanized totality theorem
  ("marking succeeds on every parse tree") — accepting the permanent tax that every
  future feature must preserve totality.
- Whether effect errors become marks in the capture set (unpublished territory) and how
  mark provenance reaches structured diagnostics.
- Whether to mechanize "incremental re-check ≡ batch check" for the query spine —
  first at the architecture level; the OOPSLA 2025 Agda development is the recipe.
- Query API v2 scope: `realizable(prefix, property)`, checker-state
  checkpoint/rollback (a Salsa snapshot is nearly this for free),
  earliest-repair-site provenance, and semantic-locality context assembly
  (`context_for(hole)`) — plus the stated rule that constraints gate code
  emission, never the model's reasoning tokens.

**Timing.** The core calculus and interpreter are being written now; marking decisions
are cheapest before elaboration hardens. API v2 sequences with the v0.2 query API.

## 5. Deterministic simulation testing as a checked guarantee

**The gap.** The vision already scopes determinism ("runtime nondeterminism enters only
through declared effects" — [vision.md](vision.md)), and the runtime research chose
fuel preemption. Nothing decides the payoff: a test-mode architecture, the simulation
surface, the record/replay story, or the theorem that makes the claim honest.

**The verified frontier.** No shipped language makes whole-program DST a
compiler-checked guarantee, and no mechanized theorem links any simulator's schedule
space to real executions — the ecosystem's own curated list has zero language-level
entries (<https://github.com/ivanyu/awesome-deterministic-simulation-testing>). The
industry evidence is a list of workarounds for languages that don't cooperate:
FoundationDB **built a language** (Flow) to get DST by unchecked discipline
(<https://apple.github.io/foundationdb/testing.html>); Antithesis built a deterministic
*hypervisor* because no runtime owns scheduling, time, and entropy
(<https://antithesis.com/blog/deterministic_hypervisor/>); Rust teams override libc
symbols and still leak nondeterminism through dependencies
(<https://s2.dev/blog/dst>); Polar Signals forked the Go runtime to seed goroutine
scheduling. The decisive cautionary tale: Pony shipped a deterministic testing mode
without a static guarantee, and it **silently rotted for four years** — scheduler paths
read real clocks and ASLR leaked addresses into actor ordering
(<https://www.ponylang.io/blog/2026/06/improving-runtime-test-coverage/>). Go just
shipped the time-only slice as stdlib (`testing/synctest`, GA in 1.25 —
<https://go.dev/blog/synctest>): the window is open but moving. The nearest precedents
stop short in instructive ways: Haskell's io-sim unifies simulation, partial-order
exploration, and property testing in one library — but by typeclass discipline, with no
compiler guarantee and no theorems
(<https://www.well-typed.com/blog/2025/10/an-introduction-to-io-sim/>); OCaml's DSCheck
drives its model-checking scheduler through effect handlers — direct evidence that
effects are the natural scheduling hook
(<https://github.com/ocaml-multicore/dscheck>); and AWS validates the demand at
S3/DynamoDB scale with the P modeling language
(<https://dl.acm.org/doi/10.1145/3712057>), whose known cost — models drift from code —
is precisely what disappears when the implementation *is* the model. The theorem has
ready-made formal shape: soundness/completeness w.r.t. Mazurkiewicz-trace abstraction
(optimal DPOR, JACM 2017 — <https://dl.acm.org/doi/10.1145/3073408>) plus PCT's
mechanizable probabilistic bug-finding bound (ASPLOS 2010), calibrated by the empirical
result that exhaustive exploration rarely completes and guided sampling wins
(SCTBench — <https://dl.acm.org/doi/10.1145/2858651>). And rr's fragile
hardware-counter trick for replaying preemption
(<https://www.usenix.org/conference/atc17/technical-sessions/presentation/ocallahan>)
is exactly what fuel counting provides portably, by design.

**Why it matters.** Wizzy's pillars make the missing guarantee nearly free: `uses`
clauses *enumerate the mock surface* (a dependency that touches time cannot type-check
as pure — undeclared nondeterminism is a type error, the anti-rot property Pony
lacked), the fuel scheduler is a portable logical clock, and the DRF theorem keeps the
race relation small and syntactic. "The first language with a machine-checked link
between its test scheduler and its real scheduler" is a claimable theorem, and
`(seed, fuel schedule, effect log)` is a complete production trace — time-travel bug
reports without rr's infrastructure.

**What the ADR must decide.**

- The controlled-scheduler test mode: one runtime, two drivers (production fuel
  scheduling vs. a strategy-driven test driver — Coyote's UX on a scheduler Wizzy
  already owns); PCT/PCTCP as default strategy, DPOR as opt-in for small state spaces;
  schedule strategies as ordinary capability values.
- The simulation surface: simulated `time`/`net`/`random`/`fs` capability values in the
  stdlib, fault injection (BUGGIFY-style) as capability behavior, and the claim's exact
  form: a program that typechecks against only simulated capabilities runs
  bit-reproducibly from a seed.
- The harness library: white-box protocol invariants and hash-chained state checking
  (TigerBeetle's current direction —
  <https://tigerbeetle.com/blog/2026-08-20-protocol-aware-dst/>), and whether
  exploration coverage is measured over abstract states derived from effect signatures
  — the hand-written TLA+ models that guide today's best fuzzers (ModelFuzz, OOPSLA
  2025 — <https://dl.acm.org/doi/10.1145/3763060>) are derivable artifacts in Wizzy.
- The stdlib determinism discipline as spec-level requirements: seeded hashing,
  deterministic iteration (insertion-ordered maps are already decided), no address
  leakage into observable behavior, and the floating-point reproducibility stance.
- Record/replay: persist effect traces, not just seeds (seeds stop reproducing across
  code changes), and whether always-on production recording (~10% overhead precedent in
  actor languages) is a goal; for the Wasm backend, host-boundary recording is the
  proven pattern (Wasm-R3, OOPSLA 2024 — <https://dl.acm.org/doi/10.1145/3689787>).
- The theorem's honest scope: sound exploration of schedules — never fault-model
  coverage. Jepsen found seven crashes in the most celebrated DST system because its
  simulator didn't model the right faults
  (<https://jepsen.io/analyses/tigerbeetle-0.16.11>); FFI capabilities carry
  human-written simulation models and sit outside the theorem.

**Timing.** The discipline bullets constrain stdlib design now; the test mode lands
with v0.2 structured concurrency; the adequacy theorem rides the committed fuel-bounds
work ([formal.md](design/formal.md)).

## 6. Deadlock freedom, leak freedom, and deterministic scopes

**The gap.** The theory track claims data-race freedom and scope/cancellation
semantics. Nothing addresses *deadlock*, green-thread *leaks*, or protocol conformance
— the classes structured concurrency does not remove (a 2024 field study of Kotlin
coroutines found shipped structured concurrency still deadlocks, leaks, and misuses
cancellation in the wild — <https://drops.dagstuhl.de/entities/document/10.4230/LIPIcs.ECOOP.2024.8>).

**The verified frontier.** Two results change the cost calculus. First, deadlock *and*
leak freedom fall out of **linearity alone** when the thread/channel connectivity graph
stays acyclic — fully mechanized in Coq/Iris (LinearActris, POPL 2024 —
<https://dl.acm.org/doi/10.1145/3632889>; connectivity graphs, POPL 2022). Wizzy
already satisfies the preconditions: move-only channel endpoints are the linearity,
per-green-thread heap confinement removes shared-memory back-edges, and scopes give a
tree of lifetimes — what is missing is only a typing rule keeping endpoint transfer
acyclic. The residue (rings, bidirectional pairs) is covered by priority-annotated
channels in current theory (APCP, LMCS 2024 — <https://lmcs.episciences.org/14412>;
FORTE 2026 — <https://arxiv.org/abs/2506.20356>) or by runtime leak detection, which is
where Go landed: GC-based partial-deadlock detection found 252 leaks in one production
service and ships as Go 1.27's `goroutineleak` profile
(<https://go.dev/design/74609-goroutine-leak-detection-gc>) — detection, because
prevention was never offered ergonomically. Second, a verified absence: **no formal
semantics or mechanized theorem exists for Trio-style nurseries** — quiescence,
error-group aggregation, shielded cleanup have never been formalized. Wizzy's planned
scope theorem, stated maximally, is the first mechanized account of structured
concurrency itself. Adjacent and cheap: Kahn's 1974 discipline (deterministic processes
+ blocking single-reader channels ⇒ schedule-independent results) needs only a
capability predicate to enforce, and deterministic coordination has production-grade
performance precedent (Lingua Franca, TACO 2023 —
<https://dl.acm.org/doi/10.1145/3617687>).

**Why it matters.** "Programs in the default fragment never deadlock and never leak
green threads" — machine-checked, with zero user-facing ceremony — is a guarantee no
industrial-style language has ever shipped, and it subsumes the leak problem Go now
attacks at runtime. It extends theorems Wizzy already committed to, rather than adding
a new discipline: the 20-year session-types literature is explicitly *not* the path
(see set-aside).

**What the ADR must decide.**

- The endpoint-transfer typing rule: channel endpoints move only in ways that keep the
  thread/channel connectivity graph acyclic in the default fragment — and how the rule
  is surfaced when it bites (diagnostics, not annotations).
- The residue mechanism: an explicit `cyclic` channel kind with priority annotations,
  a runtime leak detector on the RC heap (an unreachable blocked thread *is* a leak),
  or both.
- The theorem statement, maximal form: quiescence on scope exit + ErrorGroup
  determinism + cancellation-safety of shielded cleanup + deadlock/leak freedom —
  claimed as the first mechanized nursery semantics.
- `deterministic` scopes: a capability predicate (no `time`/`random`/`Shared`, no
  `select`/timeouts) plus move-only single-consumer blocking channels — the KPN
  discipline enforced by existing `uses` machinery, with the corollary "results
  independent of fuel scheduling" stated under the fuel-bounds theorem. Opt-in only:
  the subset excludes `select` and `Shared`, so it serves testing, replay, and pure
  pipelines, not everyday code.
- `Shared`'s explicit exclusion from all of these theorems (its story is section 7).

**Timing.** Before structured concurrency ships (v0.2) — the same window as the
committed DRF theorem. The typing rule is cheap to add while channels are young and
expensive to retrofit after code exists.

### 6b. Do channel operations carry an effect? (raised by the v0.2 concurrency audit)

**The gap.** `ch.send(v)` and `ch.receive()` carry **no** effect in v0.2, so a function
that does nothing but read a channel is a compiler-verified proof of purity — and adding
`uses io` to it is rejected as a dead clause. Yet `receive` returns a different value on
each call, can suspend indefinitely, and is the one place two green threads share
anything. Three subsystems already disagree about what a channel is: the effect system
calls it pure, the exclusivity checker models it as `inout`, and the runtime gives it
reference semantics. `Shared<T>` is slated to carry a `state` effect
([design/concurrency.md](design/concurrency.md)), which makes the silence about channels
look like an oversight rather than a decision.

**The two coherent answers.** Either (a) channel operations carry `state`, matching
`Shared<T>` and making "this function talks to other threads" visible in every signature
that does; or (b) they carry nothing, because a channel is a *value you must be handed* —
the same reason `xs.push(x)` needs no effect — and effects in Wizzy are about ambient
authority rather than about mutation. Answer (b) then owes `Shared<T>` an explanation for
why it is different, and (a) owes an answer for the churn `uses state` would spread
through concurrent code.

**Decide when** the capability runtime lands in v0.3, since that is where the
authority-versus-mutation line gets drawn for everything else at once.

### 6c. Overloading by first parameter, which UFCS already implies

**The gap.** [spec/05](spec/05-functions.md) says a dot-call "resolves among **in-scope
functions whose first parameter type matches**", and that "two in-scope candidates with
the same name **and matching first parameter** is a compile error" — which says
non-matching first parameters are fine. The implementation is stricter: two functions
with the same name in one module is `duplicate-name`, full stop.

That gap has a cost now that [spec/12](spec/12-resources.md) makes `close` the name of a
resource's cleanup: a module can declare **one** resource, because it can define one
`close`. Overloaded builtins already work this way (`abs` on `Int` and on `Float` are two
`BuiltinId`s under one name, resolved by argument types), so the resolution machinery
exists; what is missing is letting user functions use it.

The Wizzy prelude gave that gap a second cost. `map` is a prelude *function* on `List`
and still a builtin on `Option`, so the two live on different shelves —
`World::prelude_fns` beside `World::prelude_values` — and resolution consults both. That
is one name overloaded by first parameter, spelled twice because a prelude function
cannot yet be. `Option.map` moves into the prelude the day it can be spelled once.

**Decide when** a real program wants two resources in one module — `std.fs` with a
`FileHandle` and a `Dir` is the obvious first one, which lands with the capability
runtime in v0.3.

### 6d. What a tagged string hands its tag

**The gap.** [spec/08](spec/08-strings.md) specifies the template protocol as

```wzi
struct TemplateValue<T> {
    value: T
    expr: String
    format: Option<String>
}
```

carried in a `values: List<TemplateValue>`. A `List` is homogeneous and Wizzy has no
variadic generics, so a literal with an `Int` hole and a `String` hole has no type. The
protocol as written cannot be declared in the language it is for.

**The three ways out.** (a) `TemplateValue` becomes an **enum** over the scalar types plus
a rendered fallback — typeable today, enough for parameterised SQL and for escaping, and
it loses user types. (b) The tag call is **variadic**, `sql(parts, v1, v2, …)` — a new
language mechanism, and Wizzy has none. (c) **Variadic generics**, which is a large type
system on its own. The decisive question is whether a tag ever needs a user type it did
not anticipate; SQL, HTML and logging all say no, which points at (a).

**Decide when** a tag is actually being written, because the answer is about what tags
need rather than about what is expressible.

### 6e. Effect rows, and the subtyping Wizzy does not have

**The gap.** [design/effects.md](design/effects.md) promises effect rows in function types
(`fn() -> T uses net`) so an effectful function value can be stored or returned — the
rank-1 boundary v0.2 draws, and the reason `escaping-effectful-fn` exists. The type
change is mechanical. The *rule* is not: with rows, `fn() -> T` and `fn() -> T uses io`
are different types, and Wizzy has no subtyping anywhere, so a pure function could not be
stored where an effectful one is expected — which is the one direction that is obviously
safe and obviously wanted.

**The two ways out.** Either rows get **width subtyping** (a smaller set flows into a
bigger one), which is the first subtyping in the language and brings variance with it; or
they stay invariant and a pure function is coerced at the *binding* site by inference,
which works for literals and fails for named functions. Neither is free, and the choice
shapes how every future higher-order API is written.

**Decide when** an example needs to store an effectful callback — the corpus rule
([ADR-0016](decisions/0016-corpus-split-and-gates.md)): build it when a program that
should work does not.

### 6f. The cursor-as-hole probe does not go through the Salsa spine

**The gap.** `expected_type` and `fits` answer *between* tokens by writing `???` at the
cursor and re-checking, which is the right answer to the right question and the wrong way
to compute it: `Session::hole_at` re-lexes, re-parses, re-lowers and re-checks every
module from scratch, bypassing the incremental spine
([compiler-architecture.md](design/compiler-architecture.md)) that exists for exactly
this.

It is gated â a probe runs only where a value could actually go, so a cursor in the
middle of an expression costs nothing â and at a probing position it is about 6 ms on a
1000-line file. An adversarial audit measured ~118 ms on a 280 KB one, and LSP completion
sits on that path.

**The fix** is to run the probe as a query over the same database, so the modules that did
not change are not re-analyzed and the check is incremental. **Decide when** a real
program is big enough for the difference to be felt â the shape of the answer is not in
doubt, only whether it is worth building before the spine carries more of the compiler.

## 7. Memory theorems:



 heap acyclicity, `Shared` cycles, allocation badges

**The gap.** The entire no-tracing-GC identity rests on reference counting being a
*complete* collector, which requires acyclic heaps — and the Perceus line **assumes**
acyclicity rather than proving it (the PLDI 2021 paper's soundness and garbage-freedom
theorems are stated for cycle-free programs, with cycles deferred to future work —
<https://dl.acm.org/doi/10.1145/3453483.3454032>). No ADR decides the cycle story for
the planned `Shared` type, and the committed reuse analysis has a checkable guarantee
layer nobody has surfaced the Wizzy way.

**The verified frontier.** No mechanized "acyclicity by construction" theorem exists
for any full language semantics (verified absence; the nearest artifact is a partial
Lean formalization of RC well-typedness for Lean's own runtime). Modes do not solve
this: OxCaml keeps its tracing GC — modes govern who may touch what, not reachability
shape. The studied answers for shared-state cycles are Verona-style regions (each
region owns its strategy; cycles confined and freed at teardown — OOPSLA 2023,
<https://dl.acm.org/doi/10.1145/3622846>; extended to Python in Pyrona, PLDI 2025) and
Nim-style trial-deletion collectors (the thing Wizzy forswears). On the guarantee
layer: the fully-in-place fragment is real and checkable — Koka ships `fip`/`fip(n)`
keywords today, the calculus is published (FP², ICFP 2023 —
<https://dl.acm.org/doi/10.1145/3607840>), FIP structures match C performance on real
trees (PLDI 2024 — <https://dl.acm.org/doi/10.1145/3656398>), and the TRMC
transformation now has an Iris-verified proof (POPL 2025 —
<https://dl.acm.org/doi/10.1145/3704915>). Destination-passing — the generalization
that writes tail-built structures into pre-allocated holes — matured into a
Coq-verified linear calculus in 2025 (<https://dl.acm.org/doi/abs/10.1145/3720423>),
the natural growth path past `fip`. Effect-compatible automatic resource
analysis arrived in research only months ago (AARA through effect handlers —
<https://arxiv.org/abs/2603.02260>), which is why bounds beyond O(1) are future scope.

**Why it matters.** "Safe fragment ⇒ every heap is a DAG ⇒ RC is complete" is the
load-bearing lemma under the whole memory story, it is first-mover, and proving it
*now* forces the `Shared` design before shared state exists in the wild. The `fip`
badge is the machine-maintained-signature philosophy applied to allocation: Koka makes
programmers *write* the keyword; Wizzy can *infer and display* it like a `uses` clause,
checked only when the author pins it as an interface promise — an inferred guarantee no
language surfaces.

**What the ADR must decide.**

- Mechanizing acyclicity in the Lean track, and its boundary: recursive closures
  compile via top-level references (no heap knots); FFI sits outside; the theorem is
  stated before `Shared` ships so `Shared` must answer to it.
- The `Shared` cycle policy: acyclic-by-type now (`Shared<T>` requires `T` to contain
  no interior `Shared`, preserving the global theorem — covers caches, config,
  broadcast), with Verona-style regions as the researched growth path for shared
  graphs — and an explicit commitment to never ship a runtime cycle collector.
- The `fip`/`fip(n)` badge: inferred bottom-up like capture sets, displayed in
  signatures, assertable to pin; what surfacing unique-mode argument requirements does
  to signature readability; spec now, enforce at the register-VM/Cranelift stage
  (a tree-walking interpreter can't honor it observably).
- Whether a linear allocation-bound tier (`alloc O(n)`) is declared future scope, with
  full polynomial AARA explicitly out.

**Timing.** The theorem statement and `Shared` fork belong with the v0.2 memory work;
they are cheap while the calculus is young. Badge enforcement waits for a compiled
backend.

## 8. Information flow on the capture-set core

**The gap.** Effects answer "what can this function *do*"; nothing tracks "where can
this *value* flow." The distinction is not academic: a function that legitimately holds
both `secrets` and `net` — the common shape of any sync tool or agent — is exactly
where effect-level tracking is blind. That is the "lethal trifecta" (private data +
untrusted input + an exfiltration channel), now a catalogued breach class (OWASP
Agentic Top 10, Dec 2025; the EchoLeak zero-click exfiltration CVE).

**The verified frontier.** The theorem slot is open and closing. Odersky's group pushed
capture checking into agent security and won CAIS 2026's best paper (TACIT —
<https://arxiv.org/abs/2603.00991>; Scala 3.8.3 ships an experimental Safe Mode), with
100% injection-blocking on their benchmark — and the paper explicitly concedes **no
formal proof of safety properties**, binary labels, and ad-hoc declassification. No
published work proves noninterference for the capture calculus or proposes capture
sets as flow labels with a theorem (verified by targeted search; Capless's own Lean
mechanization covers soundness only). Meanwhile Google and Microsoft each rebuilt
*dynamic* IFC outside the language because no language offers it (CaMeL —
<https://arxiv.org/abs/2503.18813>; FIDES, shipped experimentally in Microsoft's Agent
Framework, May 2026 — <https://arxiv.org/pdf/2505.23643>). The ergonomics objections
that killed 25 years of IFC languages (Jif, Flow Caml, Paragon — all died of annotation
burden, none of unsound theory) are answered by results Wizzy already aligns with:
coarse-grained IFC is formally as expressive as fine-grained (POPL 2019 —
<https://dl.acm.org/doi/10.1145/3290389>), labels are fully inferable (Flow Caml 2003;
bounded label polymorphism inference, 2025 — <https://arxiv.org/abs/2504.20432>), and
Rust retrofits concentrate annotations exactly where secrets live (Cocoon, OOPSLA
2024: one declassify in 397k LoC of Servo — <https://dl.acm.org/doi/10.1145/3649817> —
while having to ban interior mutability, a hazard Wizzy's value semantics removes by
construction). Two theory bridges sharpen the design: program-counter labels are
formally effect lower bounds (secure effects, POPL 2021 —
<https://dl.acm.org/doi/10.1145/3434316>), so Wizzy's `uses` machinery already carries
the control-flow half of IFC and only per-value labels are missing; and graded modal
types are the published mathematics closest to capture-sets-as-labels, with the
verified lesson that confidentiality and integrity need *separate* modalities, not one
flipped lattice (the Granule line — <https://dl.acm.org/doi/10.1145/3341714>). The
freshest type-theoretic account derives declassification as a natural consequence of
general IFC machinery rather than an aberration to be excused (OOPSLA 2025 —
<https://dl.acm.org/doi/10.1145/3764116>, with a POPL 2026 follow-up).
Declassification theory is importable, not inventable: authority-gated
downgrading with proofs (FLAC — robust declassification, nonmalleable IFC) maps
one-to-one onto capabilities-as-values.

**Why it matters.** A Lean-mechanized noninterference theorem over the capture-set core
would make Wizzy the first mainstream-intent language with *sound, machine-maintained*
taint tracking — and it upgrades derived manifests from "which capabilities" to "which
data may cross which boundary," which is the question the 2025-26 incident record
actually asks. The annotation-burden history flips when the annotator is a machine
(Dial-3) and the code author is often an agent.

**What the ADR must decide.**

- The label model: a tiny fixed lattice — {public ⊑ secret} × {trusted ⊑ untrusted} —
  carried by data capabilities in capture sets; labels declared only at stdlib
  sources/sinks (`secrets.read`, `net.send`, `log.write`), everything between inferred
  and rendered in machine-maintained clauses. No user-defined lattices in v0.x.
- Declassification as an ordinary capability (mintable, deniable, attenuable), with
  robust declassification — untrusted data can neither reach nor steer a declassifier —
  as the second theorem, and the Sabelfeld-Sands principles as spec acceptance tests.
- The theorem's honest scope: termination-insensitive noninterference, timing and
  termination channels explicitly excluded (the standard, verbatim-precedented scope) —
  and implicit-flow tracking kept coarse: fine-grained per-branch label raising mostly
  produces false positives in honest code (verified empirically), while the data half
  is what matters in the adversarial regime of injected agent code.
- The near-term lint: flag any function whose capture set combines secret sources,
  untrusted input, and an exfiltration sink — shippable before any theorem lands.

**Timing.** The lattice design is cheap now precisely because effects and capabilities
are already one theory; the theorem sequences after effect soundness (v0.2+). The
competitive window is real: EPFL has the mechanized calculus and the agent benchmark,
and is one paper away from the theorem.

## 9. Effect-aware versioning and diff certificates

**The gap.** Manifests are derived per-package ([authority.md](design/authority.md)),
but nothing decides what *versioning* means for effect signatures, or what a reviewer
(human or agent) is told about a change. The registry, the semver rule, and the review
surface are all undesigned.

**The verified frontier.** Two absences verified: **nobody has published effect-aware
or capability-aware semantic versioning** — "a minor bump that silently gains network
access is a breaking change" appears in no paper and no tool — and no proof-carrying
diff line exists (the nearest work is equivalence-checking research that never
productized, and POPL 2026's ChopChop, which is proof-carrying *synthesis*, not
review). The context: Elm mechanically enforces semver on API *shape* only;
cargo-semver-checks is a 2026 Rust Project Goal
(<https://rust-lang.github.io/rust-project-goals/2026/cargo-semver-checks.html>); and
the empirical record says shape-semver is an unreliable signal anyway — roughly a third
of Maven minor/patch releases and 28.6% of Go non-major upgrades break clients
(<https://arxiv.org/abs/2309.02894>), with behavioral change named the systematic blind
spot by the May 2026 systematic review (<https://arxiv.org/abs/2605.24397>).

**Why it matters.** This is the cheapest first-mover claim in this document — weeks of
tooling on top of committed features, no new theory — and the most legible proof of the
thesis: the compiler answering, mechanically, the two questions ecosystems currently
answer by trust. For a dependency bump: *a compromised patch release that adds
exfiltration cannot type-check as a patch release.* For an agent-written PR: *this diff
cannot perform effects outside `{fs.read}`, and no public signature changed* — effect
containment is the review question agent code actually raises, decidable today from
capture sets, honestly scoped as a bound rather than a correctness proof.

**What the ADR must decide.**

- The rule: a widened capture set on any public item is a major version; shrinking is
  compatible; the registry refuses mislabeled bumps (Elm-style enforcement, extended to
  effects).
- The queries: `public_interface(package)` (signatures + effect rows),
  `interface_diff(v1, v2) → additive | breaking | effect-breaking`, and
  `diff_certificate(base, patch)` → effect bound + interface delta, consumed by CI,
  review UIs, and the registry.
- The stability policy for public effect rows — machine-maintained `uses` clauses
  becoming public API means a widening refactor forces a major; the freezing/display
  rules that make that a feature (honesty) rather than a trap.
- The honest scope: none of this covers pure-behavioral breakage; certificates are
  bounds, not proofs of correctness.
- Whether to expose a derived `def_hash` per elaborated definition (content-addressing
  as a *query* for caching, provenance, and agent-fleet memoization — deliberately not
  as the storage/identity model; see set-aside). A third verified absence sits here:
  no published analysis of content-addressed code *for AI agents* exists — the
  accompanying essay is a free first.

**Timing.** With the manifest-soundness work (v0.3), but the rule shapes the manifest
format earlier — decide the semver semantics before any registry exists to ossify.

## 10. Purity-guaranteed incrementality (`query fn`)

**The gap.** Purity is committed as a checking device (bare signature = pure). No ADR
decides whether it is also surfaced as a *user feature* — memoization and incremental
recomputation whose correctness the compiler actually guarantees.

**The verified frontier.** No shipped language offers compiler-guaranteed memoization
derived from an effect system (verified absence, 2023-26 sweep). The one language built
around the idea — Facebook's Skip (<https://skiplang.com/>) — proved the semantics
buildable and sound (transitively effect-free memoized functions, tracked reactive
cells, dependency-graph invalidation) and died of adoption economics its successor
company explicitly names ("teams have already picked their languages") — economics
that do not apply to a language designed around the feature from day one. Everything
else is a library trusting programmer discipline: Jane Street's Incremental (reports
being "swamped by overhead" until granularity was hand-tuned), Typst's comemo, Unison's
`Tree.memo`. The costs are honestly quantified in current research: fine-grained
incremental interpretation pays ~20× memory for ~13× speed (Chordata —
<https://arxiv.org/abs/2603.19560>); the win exists only at coarse grain, opt-in. The
stdlib growth path is unusually derisked: DBSP's incremental-view-maintenance theory
(VLDB 2023 best paper — <https://www.vldb.org/pvldb/vol16/p1601-budiu.pdf>) is
**already mechanized in Lean**
(<https://github.com/tchajed/database-stream-processing-theory>), and its purity
precondition — which Feldera cannot check for Rust user functions — is a type-level
fact in Wizzy.

**Why it matters.** It converts committed machinery into a headline capability no
mainstream language has: `lru_cache`/`React.memo` semantics without the lies, plus
incremental collections whose operator purity is checked rather than hoped. The
compiler team already operates this exact machinery (the Salsa spine) internally; the
from-scratch-consistency theorem (section 4) is what makes eviction and recomputation
observationally invisible — the theorem pays rent in user-visible semantics.

**What the ADR must decide.**

- The primitive: `query fn` (or `memo fn`) — legal only on pure, deterministic
  signatures; no `inout` parameters in v1; keys are structural value equality.
- Mutable inputs: explicit `Source<T>` revision cells (Skip's tracked cells, Salsa's
  inputs) rather than ambient state.
- Eviction as *specified semantics*: results may be evicted and recomputed at any time,
  observationally invisible because pure; per-green-thread caches in v1 (confinement),
  shared caches deferred to the `Shared` story.
- The determinism boundary: anything `uses random/time/io` is disqualified by
  construction; hash-container iteration must stay deterministic (already decided) for
  query results to be legal.
- The stdlib growth path: DBSP-style `IncrSet`/`IncrMap` post-0.1, porting the existing
  Lean mechanization into the theory track.
- The honest-cost documentation: opt-in per function, coarse default granularity, never
  ambient; memory ceilings and interned/merkle hashing for large values.

**Timing.** Post-0.1 feature; decide the keyword and semantics before stdlib
collections harden, since collection API design constrains what can be a query key.

## 11. The verification dial

**The gap.** The type system is the only static property layer; no ADR decides whether
ordinary code can opt into machine-checked functional properties — refinements,
contracts — without Wizzy becoming a proof-assistant language.

**The verified frontier.** The central fact, confirmed by five independent lines: **the
alias freedom Wizzy already has is what makes verification cheap.** Verus keeps SMT
encodings near-source and verifies up to 61× faster because linearity replaces heap
reasoning (<https://dl.acm.org/doi/10.1145/3586037>); RustHornBelt and Aeneas exist to
*translate* borrows into the first-order world Wizzy natively lives in; the Move
Prover's alias-free memory model is why its whole framework verifies in minutes,
routinely, in CI, by non-experts (<https://arxiv.org/abs/2110.08362>); Flux shows
liquid refinements working "hand in glove" with ownership (PLDI 2023 —
<https://dl.acm.org/doi/10.1145/3591283>). Under mutable value semantics the frame
problem disappears syntactically — a call affects its `inout` arguments and nothing
else — so Dafny's pleasant fragment (immutable datatypes) becomes the entire language.
The failure modes are equally verified: contracts historically plateau at simple
defensive predicates (Eiffel field study, FM 2014); SMT in CI is nondeterministic
(Mariposa, FMCAD 2023: ~2.6% of queries unstable across seeds, and solver upgrades
often make it *worse*) — so the default path must be solver-free, which is now
demonstrated practical: refinement entailment via a deterministic e-graph solver, no
SMT, mechanized, in the same compiler that hosts capture checking (Bovel, Kunčak &
Odersky, 2026 — <https://arxiv.org/pdf/2605.08369>). Gradual verification has sound
semantics to adopt (unproven obligations become optimized runtime checks — Gradual C0,
TOPLAS 2024 — <https://dl.acm.org/doi/10.1145/3704808>). The industrial ceiling is
proven — AWS runs a Dafny-verified authorization engine at roughly a billion calls per
second and validated Cedar by writing the Lean model first (ICSE 2025 —
<https://dl.acm.org/doi/10.1109/ICSE55347.2025.00166>) — with the honest caveat that it
took a dedicated expert team four years, which is exactly what the dial's lower notches
exist to avoid. And the LLM evidence sets the
division of labor: proof/annotation *filling* against a verifier oracle is near-solved
at unit scale (AutoVerus: 90.7% on Verus-Bench —
<https://dl.acm.org/doi/10.1145/3763174>), while spec *generation* is weak and
reward-hackable (52.3% spec soundness on VERINA; compositional tasks collapse) — so
specs must be tiny, canonical, and human-audited, with machines filling everything
below. One more verified white space: nobody combines capture-set effects with
contracts — refinements that may mention capability values or `uses` sets would be
Wizzy-first.

**Why it matters.** This is the core thesis extended one layer up: "machines should not
be trusted with things the compiler can prove" currently stops at types; the dial
extends it to behavior, in the language best positioned to make it cheap, exactly when
the historical annotation-burden objection is dissolved by machine authorship.

**What the ADR must decide.**

- The surface: `where` refinements on types plus `requires`/`ensures` and ghost/`spec`
  functions (no macros needed — keyword-level ghost code is proven out); what v0.x
  explicitly excludes (quantifiers, Dafny-class proof authoring).
- The notches: a deterministic, SMT-free entailment core in the default build path
  (e-graph style); quantifier-free SMT as an opt-in notch — pinned solver version,
  cached, never blocking the default build (the Mariposa rule); bounded checking as the
  test-time notch; gradual semantics for the remainder — and the trap semantics when a
  dynamic obligation fails (panic vs. `Result`).
- Inference-first policy: liquid-style refinement inference in the query spine, so
  annotations concentrate at API boundaries the way the evidence says they do.
- The AI workflow contract: obligations exposed per-hole through generation-time
  queries ("which obligation failed, where"), consistency checking for machine-proposed
  specs, human sign-off on the spec layer.
- The research track: capture-set-aware contracts (post-0.1, publishable) — nearest
  published neighbors are refinement types for algebraic effects (POPL 2024 —
  <https://dl.acm.org/doi/10.1145/3633280>) and the relational separation logics for
  handlers now available as proof machinery (blaze, POPL 2026 —
  <https://doi.org/10.1145/3776676>), the latter also directly relevant to the DRF
  theorem (handler-based concurrency refining true concurrency).

**Timing.** Post-0.1 feature; only the grammar reservation (`where`, `requires`,
`ensures`) may need earlier protection while the surface syntax is still soft.

## Researched and set aside

Recorded so they are not re-litigated from scratch; each names its kill reason and its
revisit condition.

- **User-facing session types / MPST.** Twenty years of non-adoption with verified
  causes: endpoint linearity + protocol IDLs are exactly the ceremony Wizzy refuses,
  flagship implementations are dormant, and the foundational metatheory itself needed
  mechanized repair in 2025 (flaws found in the original subject-reduction proof —
  <https://drops.dagstuhl.de/entities/document/10.4230/LIPIcs.ECOOP.2025.31>). Section
  6's acyclicity route delivers the headline guarantee without any of it. The MPST
  proof techniques remain useful inside the Lean track.
- **A typestate feature.** Subsumed: value semantics already solves aliasing — the hard
  part — so state-per-type + move + `Result` *is* typestate (`open(self: ClosedFile) ->
  Result<OpenFile>`). A dedicated mechanism would violate one-mechanism-per-job.
  Document as a design pattern; consider diagnostics for used-moved-state.
- **Choreographic programming.** Deadlock-freedom-by-construction is real and now
  mechanized even with dynamic forking (<https://arxiv.org/abs/2605.23031>), but the
  guarantee stops at the choreography boundary and in-process payoff is thin. Revisit
  as a generation-time stdlib layer if Wizzy grows a distributed story.
- **Content-addressed code as the identity/storage model.** Unison 1.0 (Nov 2025)
  verified the adoption wall: abandoning git-native tooling is the cost, and the
  ecosystem stayed small. Wizzy takes the derived `def_hash` query instead (section 9).
- **Tree-native merge as a headline feature.** Structured merge without semantics
  produces *silent* mis-merges — verified at scale (30-40k real merges, OOPSLA 2017 —
  <https://dl.acm.org/doi/10.1145/3133883>). Safe only as a compiler query whose output
  is re-checked by the incremental spine (sections 4/9 machinery); second wave. The
  theory endpoint to watch: typed collaborative editing where all edits commute,
  eliminating merge algorithms entirely (Grove, POPL 2025 —
  <https://dl.acm.org/doi/10.1145/3704909>) — gated on structure-editing adoption.
- **Runtime IFC hybrids (faceted values, secure multi-execution).** Verified consensus:
  the runtime/memory overhead is why they never mainstreamed. Wizzy's static-first
  stance (section 8) is the right fit for an RC runtime; at most a debug-interpreter
  mode later.
- **Full polynomial resource analysis (RaML-class AARA).** LP-heavy, subset-restricted,
  amortized rather than worst-case, and effect-compatible AARA only reached research in
  2026. The `fip`/`fip(n)` tiers (section 7) deliver the valuable fragment first.
- **LVars-style deterministic parallelism.** Sound but premature; Wizzy's near-term
  determinism story is `deterministic` scopes (section 6). Keep on the shelf for a
  future `Shared`/merge-variant design.
