# Decision Records

Every accepted design decision in Wizzy is recorded here. Format and rules:
[CONTRIBUTING.md](../../CONTRIBUTING.md). A decision is revisited only by a superseding
ADR citing new evidence. The [foundation matrix](../research/foundation-law-matrix.md)
indexes every current/superseded edge and its implementation evidence; neither a newer
date nor untracked prose silently wins.

| ADR | Decision |
| --- | --- |
| [0001](0001-rust-stage0.md) | Stage-0 implementation in Rust |
| [0002](0002-let-var-bindings.md) | `let`/`var` keywords always required |
| [0003](0003-value-semantics-inout.md) | Value semantics + explicit `inout` |
| [0004](0004-try-prefix-errors.md) | `try` prefix error propagation |
| [0005](0005-colorless-concurrency.md) | Colorless Go-style concurrency |
| [0006](0006-string-interpolation.md) | Always-on `{}` interpolation + tagged strings |
| [0007](0007-comments-doc-comments.md) | `//` comments + `///` doc comments |
| [0008](0008-effects-dial-3.md) | Effects always visible, machine-maintained |
| [0009](0009-layered-authority.md) | One-job-per-layer authority model |
| [0010](0010-memory-optimized-rc.md) | Compiler-optimized RC + reuse analysis |
| [0011](0011-interpreter-before-vm.md) | Tree-walking interpreter before bytecode VM |
| [0012](0012-generics-in-v01.md) | Restricted generics in v0.1 |
| [0013](0013-numeric-semantics.md) | `Int` 64-bit trap-on-overflow; `Float` f64 |
| [0014](0014-newline-termination.md) | Newline-terminated statements, no semicolons |
| [0015](0015-object-model.md) | Structs + traits + ADTs; `resource` as contract |
| [0016](0016-corpus-split-and-gates.md) | Example corpus split; evidence-gated roadmap |
| [0017](0017-call-syntax-constructors.md) | Call-syntax constructors `Point(x: 1)` |
| [0018](0018-research-pass-refinements.md) | Research-pass refinements (batch amendment) |
| [0019](0019-one-loop.md) | Superseded one-keyword loop surface |
| [0020](0020-simplicity-triple.md) | No string `+`; UFCS (`a.f(b)` ≡ `f(a, b)`); tuples stay minimal |
| [0021](0021-calls-and-constants.md) | No operator overloading; optional labels; constant defaults; top-level `let` |
| [0022](0022-shortcuts.md) | `??` and `?.` Option sugar; tuple assignment; no `++`; `List` confirmed |
| [0023](0023-theory-first.md) | Theory-first stance: capture-set effect core; a theory track to mechanize; mode-framed memory |
| [0024](0024-derived-traits.md) | Operation traits derived structurally; bounds are their only syntax |
| [0025](0025-resource-cleanup.md) | What "must be consumed" means at a non-local exit |
| [0026](0026-interop-components.md) | The foreign boundary is a capability boundary (Wasm components) |
| [0027](0027-serialization.md) | `Json` is a derived serialization trait, with `as "key"` |
| [0028](0028-stdlib-scope.md) | A large standard library over a small trusted core |
| [0029](0029-marked-core.md) | Wizzy Core is a marked calculus — every program text has a meaning |
| [0030](0030-deterministic-simulation.md) | A capability ships with its simulator |
| [0031](0031-liveness.md) | Deterministic scopes remain; endpoint-resource liveness claims are superseded |
| [0032](0032-shared-acyclic.md) | `Shared<T>` requires `Data`; no cycle collector; `fip` inferred |
| [0033](0033-information-flow.md) | Capture sets are flow labels; declassification is a capability |
| [0034](0034-effect-versioning.md) | A widened capture set is a major version; diff certificates |
| [0035](0035-query-fn.md) | `query fn` — memoization the compiler guarantees |
| [0036](0036-verification-dial.md) | The verification dial is solver-free by default |
| [0037](0037-surface-forks.md) | Channel effects, first-parameter overloading, tag payloads, effect rows |
| [0038](0038-signature-disclosure.md) | A clause is written when it is a promise; inferred clauses are shown, not written |
| [0039](0039-ambient-boundary.md) | Ambient authority stops at a package boundary |
| [0040](0040-fip-compatibility.md) | `fip` is backend-independent; compatibility covers every public clause |
| [0041](0041-evidence-source.md) | Evidence is generated at volume; ADR-0016's two modes written down |
| [0042](0042-theory-sequencing.md) | The calculus gates v0.3; no theorem gates a release; every guarantee names its evidence class |
| [0043](0043-try-precedence.md) | `try` binds at the unary level; no distribution, no parse-level refusal |
| [0044](0044-multi-line-strings.md) | Triple-quoted multi-line strings, interpolating, indent-stripped; no raw form |
| [0045](0045-never-expressions.md) | `return`/`break`/`continue` are `Never`-typed expressions |
| [0046](0046-binders-are-patterns.md) | Every binder is an irrefutable pattern; parameters included; no tuple field access |
| [0047](0047-diagnostics-are-answerable.md) | No suppression, ever — a warning must be answerable in the language |
| [0048](0048-sort-by-key.md) | `sort_by_key` plus a compiler-known `Desc`; sorting is stable |
| [0049](0049-callable-fields.md) | A dot-call prefers a callable field; a collision is `ambiguous-call` |
| [0050](0050-construction-and-patterns.md) | Bare variants and struct shorthand in both construction and patterns |
| [0051](0051-ranges-are-values.md) | `Range` is a value — one type, Int-only, lazy |
| [0052](0052-imports-name-their-binding.md) | Every import names its binding: `as` is mandatory; no glob |
| [0053](0053-line-continuation.md) | Both dot directions continue a line; `?.` joins; fmt writes leading |
| [0054](0054-boolean-operators.md) | `&&`, `\|\|` and `!` stay punctuation — the one stated exception |
| [0055](0055-naming-is-checked.md) | Naming is a `wzi check` error; case is grammar; interop names are mapped |
| [0056](0056-reserved-ledger.md) | The reserved ledger: `where`/`defer` shut, punctuation set closed |
| [0057](0057-strings-count-characters.md) | `len` counts characters; `byte_count`; named slicing; no `Char` |
| [0058](0058-float-is-total.md) | `Float` is total — no NaN, no Infinity; shortest round-trip `Show` |
| [0059](0059-docs-are-prose.md) | Doc comments are prose; examples are tests |
| [0060](0060-formatter-frozen.md) | The formatter is frozen: 90 columns, no options, ever |
| [0061](0061-loops-and-matching-stand.md) | The loop set and the matching set stand; no `if let`, no fourth form |
| [0062](0062-bootstrap-subset.md) | The bootstrap subset, and the three stdlib gaps v0.4 needs |
| [0063](0063-migration-mechanics.md) | A breaking change ships a fix or an error; never a silent shift |
| [0064](0064-tag-protocol-deferred.md) | ADR-0037 §3's tag protocol is struck, not replaced |
| [0065](0065-type-syntax.md) | Optional types use `T?`; empty collections use named constructors |
| [0066](0066-one-symbol-one-job.md) | One symbol has one job, with one readability exception for `..` |
| [0067](0067-set-and-deque.md) | `Set<T>` and `Deque<T>` enter the prelude |
| [0068](0068-leetcode-evidence.md) | A graded problem catalogue adds complexity evidence |
| [0069](0069-float-order-agrees-with-equality.md) | Finite `Float` order is numeric and agrees with equality |
| [0070](0070-dot-call-viability-is-input-local.md) | Dot-call viability is input-local; result context never selects meaning |
| [0071](0071-identity-payloads-require-data.md) | Identity-owned payloads require structural `Data` |
| [0072](0072-parameter-patterns-without-names-are-positional.md) | Composite parameter patterns are positional-only |
| [0073](0073-bitwise-int-uses-the-fixed-width-pattern.md) | Named `Int` bitwise functions use its fixed 64-bit pattern |
| [0074](0074-top-level-let-uses-value-case.md) | Top-level `let` uses the same `snake_case` as every value |
| [0075](0075-naming-grammar-and-semantic-renames.md) | Exact name grammar; renames are semantic project transactions |
| [0076](0076-nullary-variants-are-values-not-calls.md) | Nullary variants are values, never zero-argument calls |
| [0077](0077-ordering-keys-are-evaluated-before-mutation.md) | Key sorting evaluates front-to-back before mutation |
| [0078](0078-contracts-use-clauses-not-closed-syntax.md) | Contracts use `requires`/`ensures`; `where` and `@` stay shut |
| [0079](0079-one-explicit-type-application.md) | One explicit `callee<T...>(args...)` form; structural function values are positional |
| [0080](0080-uses-projects-nominal-captures.md) | `uses` is the authority projection of nominal capture facts |
| [0081](0081-opaque-types-seal-construction.md) | `opaque` nominal types expose a name and operations, not construction or representation |
| [0082](0082-linearity-is-structural.md) | Resources make aggregates linear; `Copy` and cleanup derive structurally |
| [0083](0083-one-runtime-driver.md) | One production/simulation driver; deterministic scopes and process exit are explicit |
| [0084](0084-information-flow-is-not-authority.md) | Per-value information flow is separate from authority; exact flows replace heuristics |
| [0085](0085-the-core-gate-is-an-executable-relation.md) | The Core gate requires complete executable rules and rule-to-fixture traceability |
| [0086](0086-native-execution-holds-the-performance-gate.md) | Native execution holds the performance gate; optimized RC remains the memory model |
| [0087](0087-public-opaque-types-carry-the-copy-contract.md) | A public ordinary opaque type's hidden representation must be structurally `Copy` |
| [0088](0088-deterministic-scopes-count-owners-by-task.md) | Deterministic-scope owners are counted by task, not by site |
| [0089](0089-characters-convert-to-code-points.md) | A character and its code point convert |
| [0090](0090-integer-arithmetic-answers-on-request.md) | Every trapping numeric operation has a `checked_` partner |
| [0091](0091-raw-strings-are-a-word-prefix.md) | `raw` is a string prefix, and the only one the compiler owns |
| [0092](0092-dot-calls-reach-the-type-s-home-module.md) | A dot-call reaches the receiver type's home module |
| [0093](0093-an-import-may-name-a-type.md) | An import may name a type, which brings its variants into scope |
| [0094](0094-the-evidence-gated-collection-surface-lands.md) | The evidence-gated collection surface lands, `Heap` included |
| [0095](0095-removing-a-map-entry-is-constant-time.md) | Removing a map entry is amortized O(1); a tombstone holds the order |
| [0096](0096-a-leading-operator-continues-its-line.md) | A leading operator continues its line, and `wzi fmt` writes that form |
| [0097](0097-the-ordered-containers-share-one-representation.md) | `Set` takes the `Map`'s tombstoned representation; oldest-entry lookup is amortized O(1) |
| [0098](0098-catalogue-findings-carry-executable-claim-checks.md) | Every graded-catalogue finding carries a compiler-checked premise |
| [0099](0099-compiler-protocol-input-is-bounded.md) | Compiler protocol input has one bounded reader and recoverable framing |
| [0100](0100-only-bound-clean-programs-execute.md) | Only a clean check bound to its exact modules can compile or execute |
| [0101](0101-display-counts-are-bounded-before-allocation.md) | Format counts are bounded and string repetition reserves before copying |
| [0102](0102-editor-buffers-are-program-inputs.md) | Editor buffers rebuild every affected program transactionally |
| [0103](0103-uses-merge-is-base-aware.md) | `uses` merging is base-aware and never invents public headroom |
| [0104](0104-unreleased-semantics-need-no-migration-epoch.md) | Unreleased semantics do not create a compatibility epoch; `String.len` now counts characters |
| [0105](0105-entry-errors-are-host-outcomes.md) | A returned entry error is host outcome data, never hidden guest `io`/`proc` |
| [0106](0106-mutating-iteration-is-an-exclusive-element-projection.md) | Mutating iteration exclusively takes and writes back each List element |
| [0107](0107-native-optimization-follows-pointwise-proofs-and-ownership.md) | Native representation optimizations require pointwise proofs and ownership-ended arena reuse |
| [0108](0108-a-conditional-has-one-layout.md) | One conditional chain makes one compact-or-multiline layout decision |
| [0109](0109-editor-protocol-state-is-lossless-and-negotiated.md) | Editor protocol state preserves URI identity and negotiates encodings and edits |
| [0110](0110-tool-protocol-state-and-query-schemas-are-one-contract.md) | MCP lifecycle and typed query schemas are one executable dispatch contract |
| [0111](0111-a-heap-has-multiset-equality-but-no-language-order.md) | `Heap` has multiset equality but derives neither `Ord` nor `Hash` |
| [0112](0112-completed-request-ids-are-not-session-state.md) | A completed JSON-RPC request ID is not append-only MCP session state |
| [0113](0113-mcp-eras-and-application-state-are-explicit.md) | MCP is dual-era and modern application state is named by bounded workspace handles |
| [0114](0114-portable-bytecode-is-a-closed-runtime-contract.md) | Portable bytecode is a closed, canonical contract executed by a compiler-independent `no_std + alloc` runtime |
| [0115](0115-portable-images-are-verified-and-budgeted.md) | Portable images carry exact imports and scalar signatures, validate before effects, and execute within explicit budgets |
| [0116](0116-map-literal-collisions-are-explicit-abandonment.md) | Map literal collisions retain displaced values for ordered structural cleanup before result delivery |
| [0117](0117-one-spelling-per-loop-intent.md) | One canonical spelling per loop intent: `for`, `while`, `loop` |
| [0118](0118-unreleased-migrations-close-with-their-spelling.md) | Pre-release migration clauses close with their spelling; an invalid import gains no binding |
| [0119](0119-a-rejected-import-is-a-mark.md) | A rejected import answers queries under its own fix-it and binds nothing |
| [0120](0120-shadowing-yields-a-call-it-cannot-take.md) | Shadowing is decided per call: a tier that cannot take the call yields to the tiers it hid |
| [0121](0121-an-inferred-type-has-a-ceiling.md) | An inferred type has a node ceiling, so growth that outruns its source is a mark rather than a hang |
| [0122](0122-the-freeze-covers-what-compiles.md) | The syntax freeze fixes what an accepted program means; a form nothing compiles with is reserved, not frozen |
| [0123](0123-a-root-grant-is-what-was-checked-and-permitted.md) | A launch materializes the root capability as exactly the effects the checked entry needs and the flags covered |
| [0124](0124-source-is-what-it-renders.md) | A character that renders as nothing or reorders text is refused wherever it sits |

## Researched and not taken

A rejected fork is a decision too. Each names its kill reason and the condition that would
reopen it; several were rejected *by* an ADR above rather than before it, and cite it.

### Rejected by a decision

- **Linked foreign code — C ABI or Rust crates.** A linked call is the hole: foreign code
  enters the address space and is trusted with everything in it, and three separate
  guarantees stop there ([ADR-0026](0026-interop-components.md)). The cost of
  refusing it is a smaller reachable ecosystem, knowingly accepted. **Revisit if**
  component-model overhead proves fatal for a case that genuinely matters and cannot be
  restructured — with the measurement, not the assumption.
- **Linear channel endpoints as the default surface.** The endpoint-transfer analysis in
  [ADR-0031](0031-liveness.md) did not ship, changed the specified shared-channel model,
  and would not close task-result identity cycles. [ADR-0071](0071-identity-payloads-require-data.md)
  keeps shared channels, makes identity-owned payloads acyclic, and leaves deadlocks to
  the runtime all-blocked detector. **Revisit if** real topology evidence justifies a
  static liveness discipline; priority-annotated channels remain the researched route.
- **Two channel kinds** — a linear `Pipe<T>` beside a shared `Channel<T>`. Two constructs
  that are secretly one, which the design's opening rule refuses. ADR-0071 keeps the one
  shared `Channel<T>` surface.
- **`Weak<T>` and a debug-mode cycle detector.** Weak references exist only to break
  cycles, and [ADR-0032](0032-shared-acyclic.md) makes cycles unrepresentable.
  A debug-only detector also means two behaviours for one program, which makes the
  guarantee untestable. **Never revisited for a runtime cycle collector**, which is
  refused outright; regions are the growth path if shared graphs become necessary.
- **Verona-style regions.** Genuinely the right answer for shared graphs (OOPSLA 2023;
  Pyrona, PLDI 2025), and a second memory model layered on the first. **Revisit if** a
  real program needs a shared graph that cannot be expressed as indices into a
  `Shared<Map>`.
- **Variadic tag calls and variadic generics.** Each is a whole language mechanism for one
  feature ([ADR-0037](0037-surface-forks.md) §3). The enum is a closed-world
  existential; **revisit if** a tag needs open user types, at which point existential
  packaging is the researched route and the enum is its degenerate case.
- **User-defined information-flow lattices.** An open lattice is a type system users must
  design ([ADR-0033](0033-information-flow.md)). Out for v0.x; the fixed 2×2 is
  one they only have to read.
- **Decoding-side queries** — `realizable(prefix, property)`, checkpoint/rollback,
  constrained emission ([ADR-0029](0029-marked-core.md)). The research is real
  (ChopChop POPL 2026; Hydra; CRANE) and the payoff lands inside an inference server's
  decoding loop, which Wizzy does not own. The verified negative result also matters:
  naive constraint masking measurably degrades model reasoning. **Revisit if** Wizzy
  ships or embeds an inference path of its own — the language-side oracle is already
  built, only the loop is missing.
- **Content-addressed code as the identity and storage model.** Unison 1.0 (Nov 2025)
  verified the adoption wall: abandoning git-native tooling is the cost.
  [ADR-0034](0034-effect-versioning.md) takes the derived `def_hash` *query*
  instead, which is the useful half without the wall.

### Rejected on the research

- **User-facing session types / MPST.** Twenty years of non-adoption with verified causes:
  endpoint linearity plus protocol IDLs are exactly the ceremony
  [ADR-0020](0020-simplicity-triple.md) refuses, flagship implementations are
  dormant, and the foundational metatheory itself was repaired in a proof assistant in
  2025 after flaws in the original subject-reduction proof — `cited`, and theirs. The
  `specified` language leaves deadlocks to its runtime all-blocked detector and offers no
  static liveness guarantee; the ceremony remains unjustified by its corpus. The MPST
  proof techniques stay useful if future topology evidence reopens that question.
- **A typestate feature.** Subsumed: value semantics already solves aliasing — the hard
  part — so state-per-type plus move plus `Result` *is* typestate
  (`open(self: ClosedFile) -> Result<OpenFile>`). A dedicated mechanism would violate
  one-mechanism-per-job. Documented as a design pattern; consider diagnostics for
  used-moved-state.
- **Choreographic programming.** Deadlock-freedom-by-construction has been proved in a
  proof assistant even with dynamic forking — `cited`, and theirs — but the guarantee
  stops at the choreography boundary and the in-process payoff is thin. **Revisit** as a
  generation-time stdlib layer if Wizzy grows a distributed story.
- **Tree-native merge as a headline feature.** Structured merge without semantics produces
  *silent* mis-merges — verified at scale (30–40k real merges, OOPSLA 2017). Safe only as
  a compiler query whose output is re-checked by the incremental spine; second wave. The
  theory endpoint to watch is typed collaborative editing where all edits commute (Grove,
  POPL 2025), gated on structure-editing adoption.
- **Runtime IFC hybrids** — faceted values, secure multi-execution. Verified consensus:
  the runtime and memory overhead is why they never mainstreamed. The static-first stance
  ([ADR-0033](0033-information-flow.md)) fits an RC runtime; at most a
  debug-interpreter mode later.
- **Full polynomial resource analysis (RaML-class AARA).** LP-heavy, subset-restricted,
  amortized rather than worst-case, and effect-compatible AARA only reached research in
  2026. The `fip`/`fip(n)` tiers ([ADR-0032](0032-shared-acyclic.md)) deliver
  the valuable fragment first; a linear `alloc O(n)` tier is declared future scope.
- **LVars-style deterministic parallelism.** Sound but premature; the near-term
  determinism story is `deterministic` scopes
  ([ADR-0031](0031-liveness.md) §4). Keep on the shelf for a future
  `Shared`/merge-variant design.
- **SMT as the default verification path.** Verified unstable: ~2.6% of queries flip
  across seeds, and solver upgrades often make it worse (Mariposa, FMCAD 2023). A build
  that fails on Tuesday and passes on Wednesday is not a build, so SMT is an opt-in notch
  with a pinned version and the deterministic e-graph core is the default
  ([ADR-0036](0036-verification-dial.md)).
