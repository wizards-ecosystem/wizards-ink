# Decision Records

Every accepted design decision in Wizzy is recorded here. Format and rules:
[CONTRIBUTING.md](../../CONTRIBUTING.md). A decision is revisited only by a superseding or
amending ADR citing new evidence. The [foundation matrix](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/foundation-law-matrix.md),
frozen at the evidence tag by [ADR-0174](0174-evidence-lives-outside-the-tree-and-a-declaration-is-a-page-plus-a-tag.md),
indexes every current/superseded edge through ADR-0173 and its implementation evidence; neither a newer
date nor untracked prose silently wins. Records 0125 to 0136 reconcile the law with the
owner-approved [source program](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/archive/godfile-2026-09-03.md); where an old
record's own revisit trigger did not fire, the new record says so and cites the owner
decision instead.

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
| [0029](0029-marked-core.md) | Wizzy Core is a marked calculus: every program text has a meaning |
| [0030](0030-deterministic-simulation.md) | A capability ships with its simulator |
| [0031](0031-liveness.md) | Deterministic scopes remain (removed by ADR-0182); endpoint-resource liveness claims are superseded |
| [0032](0032-shared-acyclic.md) | `Shared<T>` requires `Data`; no cycle collector; `fip` inferred |
| [0033](0033-information-flow.md) | Capture sets are flow labels; declassification is a capability |
| [0034](0034-effect-versioning.md) | A widened capture set is a major version; diff certificates |
| [0035](0035-query-fn.md) | `query fn`: memoization the compiler guarantees |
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
| [0047](0047-diagnostics-are-answerable.md) | No suppression, ever: a warning must be answerable in the language |
| [0048](0048-sort-by-key.md) | `sort_by_key` plus a compiler-known `Desc`; sorting is stable |
| [0049](0049-callable-fields.md) | A dot-call prefers a callable field; a collision is `ambiguous-call` |
| [0050](0050-construction-and-patterns.md) | Bare variants and struct shorthand in both construction and patterns |
| [0051](0051-ranges-are-values.md) | `Range` is a value: one type, Int-only, lazy |
| [0052](0052-imports-name-their-binding.md) | Every import names its binding: `as` is mandatory; no glob |
| [0053](0053-line-continuation.md) | Both dot directions continue a line; `?.` joins; fmt writes leading |
| [0054](0054-boolean-operators.md) | `&&`, `\|\|` and `!` stay punctuation: the one stated exception |
| [0055](0055-naming-is-checked.md) | Naming is a `wzi check` error; case is grammar; interop names are mapped |
| [0056](0056-reserved-ledger.md) | The reserved ledger: `where`/`defer` shut, punctuation set closed |
| [0057](0057-strings-count-characters.md) | `len` counts characters; `byte_count`; named slicing; no `Char` |
| [0058](0058-float-is-total.md) | `Float` is total: no NaN, no Infinity; shortest round-trip `Show` |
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
| [0082](0082-linearity-is-structural.md) | Resources make aggregates linear; `Copy` and cleanup derive structurally; its generic clauses superseded by ADR-0179 |
| [0083](0083-one-runtime-driver.md) | One production/simulation driver; deterministic scopes (removed by ADR-0182) and process exit are explicit |
| [0084](0084-information-flow-is-not-authority.md) | Per-value information flow is separate from authority; exact flows replace heuristics |
| [0085](0085-the-core-gate-is-an-executable-relation.md) | The Core gate requires complete executable rules and rule-to-fixture traceability |
| [0086](0086-native-execution-holds-the-performance-gate.md) | Native execution holds the performance gate; optimized RC remains the memory model; the numeric bound superseded by ADR-0176 |
| [0087](0087-public-opaque-types-carry-the-copy-contract.md) | A public ordinary opaque type's hidden representation must be structurally `Copy` |
| [0088](0088-deterministic-scopes-count-owners-by-task.md) | Deterministic-scope owners are counted by task, not by site (superseded by ADR-0182) |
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
| [0106](0106-mutating-iteration-is-an-exclusive-element-projection.md) | Mutating iteration exclusively takes and writes back each List element; superseded by ADR-0181 |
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
| [0125](0125-wizzy-is-frontier-first-human-first-and-evidence-bound.md) | Wizzy is frontier-first, human-first, and evidence-bound: the constitution, the identity register, the evidence vocabulary, and owner-led governance |
| [0126](0126-stability-is-earned-in-stages.md) | Stability is earned in stages: a declared Foundation Baseline, a first public preview, and 1.0, each a language level with its own migration law |
| [0127](0127-self-hosting-closes-the-compiler-not-the-runtime.md) | Self-hosting closes the compiler and first-party tools at a reproducible fixed point; a small foreign runtime substrate may remain |
| [0128](0128-there-are-two-foreign-boundaries.md) | Two foreign boundaries: capability-enforced Wasm components and generated contract-checked native C-ABI bindings, each with its named evidence class |
| [0129](0129-a-conventional-host-runs-open-and-a-build-runs-sealed.md) | A conventional host runs open by default with first-class audit and restricted modes; a build runs sealed, with declared plugins and no lifecycle scripts |
| [0130](0130-a-bug-kills-a-fault-domain-and-a-supervisor-reports-it.md) | A bug kills a fault domain and an explicit supervisor reports it; a panic never resumes its failed stack |
| [0131](0131-identity-lives-in-an-owned-graph-domain.md) | Identity and cycles live in an owned graph domain with typed generational handles; the ordinary heap stays acyclic with no collector |
| [0132](0132-a-resource-may-move-between-tasks-atomically.md) | A `Transfer`-eligible resource or exclusive capability moves between tasks atomically; ordinary data keeps value semantics across the boundary |
| [0133](0133-an-interface-is-conformed-to-explicitly.md) | A user interface is conformed to explicitly and satisfied by ordinary UFCS functions; conformance never depends on what is in scope |
| [0134](0134-systems-numerics-and-bytes-are-ordinary-types.md) | Fixed-width and unsigned integers, `Byte`, `Bytes`, bit operators, explicit overflow modes, and raw IEEE floats are ordinary types beside `Int` and finite `Float` |
| [0135](0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md) | Ordinary concurrency is structured tasks, values, moved resources, and actors; multicore and shared memory live behind that model |
| [0136](0136-six-ergonomic-changes-close-the-syntax-faucet.md) | Six ergonomic changes land before the Foundation Baseline and close the syntax faucet |
| [0137](0137-call-depth-is-a-declared-execution-budget.md) | One declared per-task guest-call budget, typed resource-limit outcome and native continuation contract |
| [0138](0138-line-separators-and-fillers-are-hidden-characters.md) | Six more code points that render as a line break or as nothing join ADR-0124's refused set |
| [0139](0139-secrets-are-minted-under-their-own-effect.md) | `std.secrets` mints under its own effect with a redacted, fixed-time-compared `Secret` holder, and `std.crypto` stays ordinary Wizzy proven by vectors |
| [0140](0140-teardown-retires-through-bounded-synthetic-turns.md) | Final VM teardown retires the deferred queue through bounded synthetic turns instead of one unbudgeted drain |
| [0141](0141-the-license-stays-permissive-and-the-name-carries-the-credit.md) | Every crate stays `MIT OR Apache-2.0`; the trademark, not the license, is the attribution mechanism; contributors sign off under the DCO with no CLA |
| [0142](0142-sign-off-certifies-what-the-owner-did-not-write.md) | DCO sign-off binds every contribution the owner did not write; the owner's own commits, machine-assisted work included, do not carry the trailer |
| [0143](0143-the-compiler-owns-its-incremental-state.md) | The stage-0 compiler owns a compact incremental query spine behind the existing database facade; Salsa is removed, and only ADR-0018's Salsa clause is superseded |
| [0144](0144-concurrent-work-is-partitioned-by-lane.md) | A roadmap row carries a `held` or `open` status, so what is ready to start is computed; a lane owns disjoint repository paths and the ready rows it works, and every ready row is assigned or parked |
| [0145](0145-wir-m-states-every-move.md) | Every WIR-M operand that can transfer ownership names a place and a copy, move or borrow mode, so the bytecode validator decides ownership without trusting the producer |
| [0146](0146-a-literal-string-is-rooted-for-the-life-of-the-process.md) | Each literal string is published once into one process-wide static root that owns it for the life of the process; threads and machines share it read-only with no count writes |
| [0147](0147-an-abnormal-exit-plan-follows-the-frame.md) | An abnormal-exit plan follows the frame: a pending-call plan names the scope plan that applies after dispatch, each writeback names its return plan, and every plan the VM can run is program data the validator checks |
| [0148](0148-checks-run-in-tiers-and-rows-are-declared-in-batches.md) | Checks run in four tiers (writing, commit, merge, nightly), so the full suite runs once per merge instead of before every commit, and the owner declares rows in weekly batches from retained runs |
| [0149](0149-a-row-starts-on-its-design-and-holds-on-its-evidence.md) | A row may start once its design dependencies hold; hardening dependencies gate only its held declaration, and each dependency edge is marked start or hold |
| [0150](0150-work-reaches-main-daily-by-reviewed-pull-request.md) | One integrator updates `main`; contributors hand work over as pull requests from their own worktrees, reviewed by someone other than the author, merged daily through the merge tier; owner questions wait for the weekly sitting |
| [0151](0151-failed-writeback-cleanup-follows-delivery-ownership.md) | A failed writeback selects cleanup for the caller ownership left by that delivery; transfers and writebacks follow resolved parameter order while argument expressions retain written order |
| [0152](0152-inserted-instructions-use-continuation-ownership.md) | An inserted Release or Jump uses its continuation target's ownership plan, including restored destinations and published results after a successful call |
| [0153](0153-dictionary-calls-declare-their-erased-ownership-abi.md) | A dictionary call declares its erased parameter ownership ABI beside one concrete target; independent transfers remain checked, and at any call a linear value that can hold no resource may go to a parameter that counts it |
| [0154](0154-persistent-frontends-bound-state-before-publication.md) | Persistent frontends bound queued and resident state before publication; LSP file identities remain local unless a future explicit capability says otherwise |
| [0155](0155-milestone-evidence-follows-delivery-stages.md) | M1 qualifies current execution paths; foreign, package and permanent obligations retain explicit later delivery stages without premature declarations |
| [0156](0156-struct-updates-start-with-the-base.md) | A struct update is `Type(..base, field: value)`, with the base evaluated once before replacements |
| [0157](0157-numeric-domains-preserve-their-values.md) | Context resolves exact integer magnitudes; bit precedence preserves type parsing; raw float transport preserves bits and arithmetic canonicalizes NaNs |
| [0158](0158-a-local-interface-argument-owns-its-conformance.md) | A local nominal interface argument can own a conformance; overlap is rejected and differing `try` errors use authority-free `ConvertsTo` |
| [0159](0159-json-preserves-optional-states.md) | Derived JSON tags only ambiguous optional layers, preserves exact integers and uses ordinary library source with checked private codecs |
| [0160](0160-private-progress-snapshots-preserve-incubation.md) | A private source-and-evidence progress prerelease creates no compatibility baseline and preserves every supported-toolchain, milestone and public-launch gate |
| [0161](0161-json-encodings-are-derived-where-std-json-is-imported.md) | A struct or enum has a JSON encoding only when every part has one and its declaring module imports `std.json`, so programs without the import pay nothing |
| [0162](0162-the-surface-batch-starts-on-the-implemented-interface-contract.md) | The surface batch rows start on the implemented interface contract and G-031 on the implemented query spine, holding after G-046 and G-028; a completion round implements a row as one task across the lanes it crosses |
| [0163](0163-a-scope-owns-its-childrens-leftover-results.md) | A scope owns its children's leftover task results and closes them in its own task at exit; a task handle cannot outlive its scope, so a deterministic scope, since removed by ADR-0182, admitted effectful task results |
| [0164](0164-a-query-reads-its-receiver.md) | A direct call lends a `read` parameter while its caller retains ownership; by-value stays the default, and caller-owned temporaries and defaults close after the call |
| [0165](0165-list-any-stops-at-the-first-match.md) | `List.any` visits Copy elements from left to right and stops at the first matching predicate result |
| [0166](0166-the-reader-study-gates-the-public-preview.md) | The six-reader predictability study moves to G-136 at the public preview; M1's G-030 holds on its executable keys |
| [0167](0167-the-integrator-declares-m1-rows-as-release-delegate.md) | The integrator is the named release delegate for M1 row, stage and milestone declarations, on the owner's evidence bar |
| [0168](0168-a-value-whose-linear-parts-moved-may-be-replaced.md) | An assignment may replace a value once every linear part of it moved; its non-linear residue is discarded |
| [0169](0169-an-inout-function-parameter-has-a-fixed-row.md) | A bare function type on an `inout` parameter has the empty row, like a field: the callee's writes are held to it and a call through the slot exercises it; a constant or default argument holds the function values it takes to the rows of their positions |
| [0170](0170-a-close-takes-its-argument-apart-and-never-closes-it-again.md) | A resource's own `close` consumes its argument only with its constructor pattern, a failing `close` cleans its argument field by field, and a scope retires its children between its body's owners and older ones; a child that still cannot run when its owner finishes unwinding passes to the scope above |
| [0171](0171-quiet-host-measurements-run-on-the-laptop-runner.md) | Quiet-host measurements, the memory record and the retention soak run on the laptop runner, the named machine for their records; the bounds and the ratio rule retired by ADR-0176 |
| [0172](0172-tier-a-cold-open-on-the-laptop-is-scaled-by-the-measured-ratio.md) | On the laptop runner, Tier A's cold-open bound was 7.41 s, the published 5 s scaled by the measured ratio of the two hosts' cold open of `0476ae39`; retired by ADR-0176, it stands only as the bound G-028 met |
| [0173](0173-the-merge-tier-runs-the-checks-the-changed-paths-need.md) | The merge tier runs what a candidate's changed paths need: the full suite for source, the documentation tests and the site workflow's checks for documentation and the site, the script tests for scripts; an unclassified path runs the full suite |
| [0174](0174-evidence-lives-outside-the-tree-and-a-declaration-is-a-page-plus-a-tag.md) | Evidence lives outside the tree; a declaration is one page in `docs/declarations/` plus an annotated tag that reaches its evidence |
| [0175](0175-five-cuts-give-each-job-one-spelling.md) | Five cuts give each job one spelling: `while let` drains, bit operators, `xs[r]`, `std.num` and `std.bytes` for rarely used numeric operations, and `Data` not nameable in source |
| [0176](0176-performance-numbers-are-information-not-doors.md) | A performance number is information: measured and reported as a comparison on a named machine, it opens and closes no door, and a declared row keeps its history |
| [0177](0177-three-kinds-of-compiler-limit.md) | A compiler limit is a program limit, which is a verdict; an answer limit, which counts what the answer contains on every path; or a request limit, which protects the host and is never a verdict or cached |
| [0178](0178-standard-library-gaps-are-decided-per-gap.md) | Library gaps are decided per gap: `(a..b).reversed()` is an opaque `Stride`, G-083 owns the small gaps, map entries stay `insert_if_absent` plus the keyed place, builders need no feature, and graph algorithm helpers wait for a consumer |
| [0179](0179-a-function-type-parameter-is-copyable-unless-marked-resource.md) | A function's or conformance's `<T>` is copyable and `<resource T>` opts in; type and interface parameters stay unrestricted, `Copy` is no longer written as a bound, slicing a maybe-linear list is refused, and the per-`Copy`-pattern plan is gone |
| [0180](0180-two-engines-with-separate-jobs.md) | Two engines with separate jobs: the VM runs `wzi run`, the REPL and `wzi test`, `wzi build` becomes ahead-of-time native under G-109, there is no tiered JIT, and the tree walker leaves the product and stays a test-only reference |
| [0181](0181-for-inout-leaves-the-language.md) | `for inout` leaves the language: an index loop does its job, and a place-yielding mechanism stays G-096's question, which [ADR-0206](0206-a-graph-domain-is-a-tagged-value-whose-handles-are-checked-positions.md) answers: no call yields a place |
| [0182](0182-scope-deterministic-leaves-the-language.md) | `scope deterministic` leaves the language and `deterministic` stops being a keyword; simulation, replay and behavior facets stay, and schedule independence under multicore is a decision point owned by M6's design |
| [0183](0183-the-subtraction-gate-runs-both-ways-and-the-thesis-can-lose.md) | The subtraction gate runs both ways: a new construct names what it removes, shipped constructs answer the closing question at each weekly sitting, and the vision page states a bet that can lose |
| [0184](0184-a-capability-is-a-value-its-minting-module-narrows.md) | Capabilities are module-owned opaque values narrowed by functions overloaded on the first parameter (`fs.read_only(caps, p)`); rights live in the value, `Denied(Denial)` names an `Enforcer`, `fs.File` is the file resource, `delegate`/`Delegated<C>`/`receive` cross tasks, `revocable` revokes, and a `test` block may take `(caps: Caps)`; `caps.with` leaves the design |
| [0185](0185-a-host-wait-is-a-completion-the-driver-reports.md) | The driver gains `submit` and `complete`; a parking host operation waits as `WaitReason::Host`, the scheduler drains completions once per turn, abandoned operations keep driver-owned buffers, and simulation scripts and replays completions |
| [0186](0186-a-child-process-runs-with-host-authority-and-the-launch-says-so.md) | Spawning is the top-level effect `process` (`FULL_AUTHORITY = ["process"]`, `proc` stays termination); children are named by qualified identity and reaped with their descendants, and a restricted launch that grants `process` warns `unconfined-child` before `main` |
| [0187](0187-host-modes-are-launch-flags-and-an-audit-is-a-run-report.md) | Open, restricted and audit are properties of the flags; restricted means any grant is named, `--deny <effect>` never existed, scoped grants get a per-effect grammar, and `--audit <path>` writes a shared `AuditReport` |
| [0188](0188-net-is-a-namespace-admitted-at-the-resolved-endpoint.md) | `net` is a namespace of `net.connect` and `net.listen`; `net.host` never resolves, the driver admits every resolved address before connect, `std.http` is ordinary Wizzy with `http.Endpoint` and a structured `http.Error`, and M2 has no TLS |
| [0189](0189-a-package-is-a-directory-resolved-by-minimal-version-selection.md) | A package is a directory with `wzi.toml` and `src/`, resolved by minimal version selection and pinned by `wzi.lock`; `wizzy.registry-v1`, tree digests, offline cache, package graph as the coherence unit; git sources and `language-level` are explicit non-decisions; the ADR-0180 packaging door is met by the corpus differential and benchmark checksums at `80cf76c` |
| [0190](0190-the-install-diff-has-six-facts-three-dispositions-and-one-hard-line.md) | The install diff has six facts, three dispositions (`warn` the default, `deny` a project's choice) and one hard line (build-time code needs a trust row); acknowledgments bound to fact digests; CI never prompts |
| [0191](0191-a-build-plugin-is-a-wizzy-program-with-a-declared-sandbox.md) | A build plugin is a Wizzy program run in restricted mode with the allowance its declaration implies; path scope staged (effect granularity until scoped `fs`); staged outputs discarded on failure; tools are trusted children |
| [0192](0192-package-integrity-is-identity-signature-and-drill.md) | Package integrity is tree-digest identity plus an Ed25519 signature (crate conditioned on `cargo deny`, else checksum-only) plus six incident drills run as tests; no SLSA or OIDC claim |
| [0193](0193-interface-queries-carry-every-public-clause.md) | `public_interface`, `interface_diff`, `diff_certificate` and `def_hash` (`fmt-1`) carry every public clause with one verdict type; `fip` is inferred and displayed with the assertion reserved; `wzi publish` refuses a mislabelled bump |
| [0194](0194-ambient-is-checked-where-a-package-boundary-is.md) | `ambient` is a provenance and a declarable marker effect, checked at the package boundary as `error[ambient-across-boundary]`; the fix-it names a capability parameter such as `fs.Dir` or `uses ambient` |
| [0195](0195-a-native-binding-is-a-contract-called-through-a-closed-shape-table.md) | A native binding is declared with clauses, called through a closed table of Rust `extern "C"` shapes, and enters Wizzy only through the `[R-DIRTY]` entry; its bodies are VM-only; `binding` is spent at item head |
| [0196](0196-a-component-is-instantiated-with-wizzy-callables-and-nothing-else.md) | A component runs on wasmtime 48 without WASI, instantiated with Wizzy callables only; sync-only; a trap is `ComponentTrap`; its class is `component-enforced` |
| [0197](0197-evidence-is-a-set-a-wrapper-cannot-shrink.md) | `EvidenceClass` is a set on every callable summary, joined by union, rendered on every surface, with the five-column table |
| [0198](0198-a-supervised-body-is-a-task-and-its-fault-is-a-value.md) | `supervise [policy] { body }` runs its body as a child task and returns `Result<T, Fault>`; `restart(limit: n)`; strategies by composition; a resource limit is supervisable |
| [0199](0199-two-drivers-two-budgets-one-deferred-output.md) | `RuntimeDriver` and `TargetDriver` have separate dependency budgets; the core Wasm module is decided in text and deferred in delivery; G-082's acceptance splits |
| [0200](0200-the-integrator-declares-m2-on-what-a-tier-runs.md) | The integrator is release delegate for M2; a clause is met by a corpus program, a test or a retained run at the declared revision; host clauses the project cannot run move to G-139, the actor benchmark to G-094, and Miri leaves the nightly jobs |
| [0201](0201-std-date-is-civil-utc-arithmetic.md) | G-081's dates clause is met by `std.date`, a pure UTC civil-date module with RFC 3339 text and a typed parse error; time zones, locales and durations wait for a program that needs them |
| [0202](0202-four-records-follow-the-m2-audit.md) | The scheduler polls the driver only while a host operation is outstanding; `terminate` on an unverifiable identity is an error; the near-name rule starts at four letters; a component store has fixed memory, table and instance limits |
| [0203](0203-eight-corrections-close-the-m2-audit.md) | `net.listen` takes a narrowed host; sockets and listeners stop on revocation; `http.Endpoint` is opaque; a runner terminates only what it started; a release signature covers `wzi.toml`; `Fault` and `Secret` are reserved; bindings lose `blocking` and function `cleanup`; `Fault.incarnation` goes |
| [0204](0204-the-core-gate-is-an-exhaustive-match-and-corpus-coverage.md) | ADR-0085's gate is an exhaustive match from every variant of every AST enum to its Core rules, a Rust list of every rule id each passing corpus program claims in its header, and corpus coverage of both; `core-index.md` is retired, and an `argued` case lives in `docs/formal/` |
| [0205](0205-the-corpus-runner-holds-the-rehearsal-and-the-fixes.md) | The corpus runner is the gate for the self-hosting rehearsal, run as a project root, and for `wzi fix`, through one fixture per machine-applicable fix; `wzi fix` writes only the root package, renames only names it declares, offers a fix unattended only where its position makes it certain, and refuses a result with an error the original did not have on that token |
| [0206](0206-a-graph-domain-is-a-tagged-value-whose-handles-are-checked-positions.md) | A graph domain is a value whose handles carry a tag the program names, a slot and a generation, checked on every access; copies share coordinates, exhausted slots retire, a domain encodes whole and a merge remaps explicitly, `Graph<N, E>` is a prelude type, and no call yields a place |
| [0207](0207-the-m4-compiler-uses-typed-ids-until-arenas-land-at-m6.md) | The M4 compiler holds its graphs in `List<T>` tables indexed by typed id structs and in maps keyed by never-reused serials, and adopts `Arena<T>` at M6 where the tag check and removal pay |
| [0208](0208-two-corrections-close-the-claims-audit.md) | The empty evidence class is spelled `checked`, not `proved`; a restricted launch runs an `opaque-native` binding only under `--allow native:<module>.<binding>` and warns `unconfined-native` |
| [0209](0209-observable-cleanup-is-lexical.md) | A binding holds its value to its block's end and a parameter to its return, released newest first with resources; a channel's queue closes there, a `resource` type parameter's value moves at every instance, and an engine may release any value that reaches no channel at any time |
| [0210](0210-neither-borrowing-across-helper-calls-nor-closure-set-dispatch-joins-the-pass-set.md) | Neither inferred borrowing across helper calls nor closure-set dispatch joins the WIR-M pass set: E-5 stopped at two qualifying programs of the three required, E-6 failed its compile-work ceiling with no measurable runtime gain; the liveness pass with reference-counting fallback stays |
| [0211](0211-a-function-type-with-no-uses-holds-no-capability.md) | A closure takes a function type written without `uses` only when none of its own captures meets a crossing clause of `[S-SPAWN]`, so a capability reaches another task only inside `Delegated<C>`; the clauses judge only a name whose capture chain reaches the judged closure's own captures |
| [0212](0212-a-restricted-launch-names-every-native-binding-it-runs.md) | A restricted launch runs a native binding of either class only when `--allow native:<module>.<binding>` names it, and warns `unconfined-native` naming the class; a `native:` grant that names no reached binding is refused |
| [0213](0213-ten-corrections-close-the-m3-records-audit.md) | G-023's Gate 1 box reads narrower at the candidate and the algorithm-corpus box takes its new text; an Acceptance naming a retired test is historical, and what nothing exercises is kept by review; a record changes only by a header line and a dated note; nothing restores evidence; a `uses` clause's order is the formatter's; `Graph.remove_node` moves its links' payloads out and a `Secret` crosses by copy; the bootstrap hop extends ADR-0127; a dependency's `uses ambient` is written by hand; ADR-0210's evidence is at the M3 tag |
| [0214](0214-wir-m-has-one-image-and-the-substrate-reads-it-through-the-verifier.md) | A compiled program has one serialized form, the canonical WIR-M image with no absolute path: compiling encodes it and decodes it through the WIR-M verifier, so every VM run is an image run and the VM reads nothing from the checker; it is a separate seam from the portable image, as trusted as the compiler that made it |
| [0215](0215-standard-output-and-input-are-exact-byte-streams.md) | `io.write`, `io.write_bytes`, `io.flush` and `io.read_bytes(n)` (exactly `n` bytes, fewer only at end of input, `None` once it ended), ambient and through `Console`, make standard output and input exact byte streams; `print` is unchanged |
| [0216](0216-an-aggregate-is-one-block-and-a-list-of-scalars-is-flat-in-one-layout.md) | A struct value, an enum value and a tuple are each one counted block sized to its variant, and a list of one scalar kind is flat at its width; both engines read and write that one layout with no copy between forms, native code counts what the VM counts, and no value leaves reference counting for regions (E-7: one program in 74 gained) |
| [0217](0217-a-package-names-its-language-level-and-a-minimum-toolchain.md) | `[package]` names a `level`, absent the first level `2026`, and a minimum `toolchain`, refused before anything compiles; a level is switches in the lexer, parser and checker keyed with the source; `wzi fix --to` moves the root package one level in one commit; packages at different levels depend on each other; the test-only `rehearsal` level is behind a non-default feature |
| [0218](0218-the-integrator-holds-a-milestone-on-retained-evidence-and-fresh-agents-stand-in-for-outside-readers.md) | From M3 on the integrator holds rows, milestones and gates without an owner declaration, once every clause runs green at one revision, the evidence is at an `evidence-*` tag and the page names it, with the audit, the diff review and the limitations part of holding; a requirement for outside people is met by fresh agents on clean environments, stated as weaker evidence; `declare_rows.py` leaves the tree |
| [0219](0219-a-request-meter-is-charged-in-thread-local-batches.md) | A thread charges a request's `work` and `storage` from an allowance of at most 1,024 units and 65,536 bytes, never past the limits, so refusal stays at the unit and usage is exact; a stop raised on another thread is seen within one batch |
| [0220](0220-the-wizzy-compiler-is-a-package-measured-against-stage-0-by-dump.md) | The production compiler in Wizzy is the package `compiler/`, which the corpus runner checks like any project, and each stage is compared with stage 0 through a canonical text dump both write: `wizc::syntax::dump` as a library function and the Wizzy frontend's `main` over standard input; the old rehearsal is not a base |
| [0221](0221-a-variant-never-takes-a-built-in-call.md) | A variant named after a built-in conversion or constructor (`Int`, `Float`, the sized numbers, `List`, `Map`, `Set`, `Deque`, `Heap`, `Bytes`) is `reserved-variant-name` at its declaration, because those calls have no qualified spelling and the variant would silently take them in every importer |
| [0222](0222-a-bound-requirement-call-indexes-its-conformance.md) | A requirement call in generic code is one `Callee::Bound` call that indexes the dictionary's conformance to its declared implementation call, instead of testing every conformance of the interface in turn |
| [0223](0223-eight-corrections-close-the-security-audit.md) | A launch loads the library of a binding only when the entry reaches it and a restricted launch grants it; every lock row is derivable from the manifests and the verified sources, and policy reads facts recomputed from the sources; a binding takes only symbols its own library defines; a component call is metered by fuel and ended by a host interrupt; an `unknown` summary is refused under a restricted launch; two IPv6 forms are classified; registry freshness, supervision bounds and image authority are stated limitations |
| [0224](0224-a-core-machine-is-the-oracle-the-engines-are-checked-against.md) | Wizzy Core runs as a machine, `crates/wizcore`, that shares nothing with the compiler and applies one named rule per step with the law-3 ghost tags watched; an elaborator turns each checked program into its terms, and the corpus requires the VM's output from every program inside the oracle's coverage; rule ids are one typed enum, `[R-SCHEDULE]` states a 4,000-unit slice, G-023's Core-reference half is checked again for the fragment the oracle covers, and the tree walker goes at the oracle's third stage |
| [0225](0225-the-fixed-point-is-held-with-the-checks-it-cannot-replace-and-the-frozen-seed-keeps-running.md) | B equal to C shows only that the compiler reproduces itself: G-113 is held on executables on the Linux reference host with an empty normalization list and eleven machine-run checks; stage 0 is frozen for features and keeps running in the scheduled seed replay, which is diverse double compilation with stage 0 as the trusted compiler, and the two-frontend differential; the seed is source, toolchain and vendored crates; an image format or helper ABI change forces a hop; typed register verification precedes the compiler of record; the substrate leaves the frozen crate through G-109 |
| [0226](0226-the-language-tables-have-one-source-that-both-compilers-read.md) | The language's own tables are written once in `crates/wizc/src`: what Wizzy can declare in Wizzy text (prelude interfaces in the prelude, compiler-owned and host types as `[[type]]` rows of `language.toml` whose order is their image position), the rest (built-in function rows with signatures in Wizzy type text, scalars, containers, lang items, effects with target forms, foreign vocabularies, reserved words, level) in `language.toml`; both compilers read it with their own readers, stage 0 once per process; families are written row by row; nothing checks copies because none are left |
| [0227](0227-inhabitation-is-a-program-limit.md) | Whether a struct or enum can hold a value is decided exactly at the patterns of its type arguments its fields apply it at; a declaration that needs more than 1,024 of them is refused by name with `inhabitation-limit`, a program limit, instead of costing exponential work |
| [0228](0228-every-register-has-a-type-at-every-instruction.md) | The image declares each register's type at a body's entry and at every instruction control reaches other than by falling through; the verifier computes the rest in one forward pass and checks every operand against it. One definition of each instruction's register effects and one instruction table serve every pass and the codec, and a running program has a guest memory budget |
| [0229](0229-generated-wrappers-are-trees-with-names-no-program-can-write.md) | A binding's and a component's wrappers and the JSON codecs are built as tree nodes, never as text; a name the generator binds is `#`, a role word and an ordinal, which no program can write, a name it refers to resolves in the module's scope (a primitive or prelude variant in the prelude alone), and a parameter a call can label keeps its spelling |
| [0230](0230-native-code-is-built-ahead-of-time-and-runs-only-what-it-compiled.md) | `wzi build` writes a standalone executable: the frontend monomorphizes, a polymorphically recursive function keeping one erased instance; Cranelift lowers the mono image into an object linked against a runtime archive with no checker in its graph, with the image as metadata and a launch computed at build from the checked source and never from the image; every instruction compiles or the build is refused; the portable image stays, on request, until G-138; the substrate leaves `wizc` into per-crate budgets with `RuntimeDriver` in `wizexec` and wasmtime only in a second archive; one CPU baseline per target; one scheduler for both engines; the hosted tier goes once every program builds; executables are byte-reproducible |
| [0232](0232-an-actor-serves-one-call-at-a-time-and-every-call-waits-for-its-reply.md) | `actor Name { fields and functions }`: a handle is `Copy` and nothing else; every call waits in a line and runs as a turn of its own, one at a time to its end, never reentrant; arguments and replies are `Transfer` and never handles, so the handle graph is acyclic, an actor retires where its last handle is released, and no call cycle can be written; a failed turn fails the actor for good and its callers raise its fault, `supervise` gets `Err`, and restart is construction; one heap, no placement surface, hot upgrade out of scope |
| [0233](0233-a-scopes-owner-cancels-a-task-through-its-handle.md) | `task.cancel()` consumes the handle and cancels the task, which unwinds at its next checkpoint and whose scope swallows the cancellation; `Task<T>` is never `Copy` or `Transfer`, so only the scope's owner can join or cancel and a cancelled task is never joined; a cleanup failure in the cancelled unwind is a child failure; `send` on a closed channel stays a panic and a producer is stopped by cancelling it; a timeout races the work against a timer in a channel and cancels both |
| [0234](0234-mechanised-proof-waits-for-core-and-covers-only-the-public-laws.md) | No proof assistant for M0 to M4 and never for the compiler: the executable Core semantics with differential testing finds bugs; once Core stops moving at M4, a Lean 4 development of a Core subset (linear ownership with moves and cleanup, effects and capabilities) in `formal/`, built by its own command and never gating a landing, covers authority and capability soundness, value semantics and exclusivity, transfer and cleanup, and only it earns `mechanized`; the multicore runtime is checked by `loom` on the code that ships |
| [0235](0235-the-repository-goes-public-when-a-checklist-holds-and-work-lands-on-main-continuously.md) | The repository, releases, packages and site go public when the integrator finds a five-item checklist true at the published commit (no secrets or personal data, licences and notices, first-contact files, true claims, pull requests only on GitHub's own runners), history unrewritten; Gate 2 no longer holds visibility; work lands on `main` continuously |
| [0236](0236-native-code-holds-machine-values-and-runs-each-task-on-its-own-stack.md) | The hosted tier is deleted; the mono image carries concrete types; a register holds a machine scalar or a pointer to an object with a 16-byte header (count, layout, tag) laid out by its type; counts are inline with a cold free at zero; collection and text operations are typed and only host operations use the generic bridge, by copy; every body is a native C-convention function whose first result is a status; each task runs on its own reserved `corosensei` stack and parks by switching stacks; failure unwinds by return through each plan's cleanup; an executable reads no image at start |
| [0237](0237-a-launch-is-derived-from-the-verified-image-it-runs.md) | A launch is derived by the host from the verified image's own code: the host operations and native bindings its entry reaches, as a WebAssembly module's imports are its authority; never from a declaration in the image and never from source; a struct's `close` is reached only when a value of it can exist; a `native:` grant admits its binding and the `ambient` marker leaves launches; a scoped grant confines only the toolchain's own output until capability values are host-minted |
| [0238](0238-a-none-struct-field-is-left-out-of-derived-json.md) | A struct field or labeled payload that is `None` is left out of derived JSON and an absent key and `null` both read as `None`; a `None` no key holds stays `null`; one encoding per type, no attribute |
| [0239](0239-seven-corrections-close-the-gate-1-audit.md) | A correctness run counts on either Linux build host or a GitHub standard runner and names it, and a timing only on the quiet laptop; one session builds from source and a second installs on a machine that built nothing; a private candidate reaches a session as a bundle; the fuzz manifest is the night's; the rehearsal migrates every package and a loose source meets the targeted error; code written before the baseline is owed migration from it; G-121 is a standing row |
| [0240](0240-a-built-program-carries-the-runtimes-notices-and-every-crate-carries-the-trademark-policy.md) | An executable `wzi build` links contains the runtime, so its distributor ships the MIT or Apache-2.0 notices, with no runtime exception; relicensing needs every contributor only when it drops the permissive notices; the licence boxes are met by the licence texts and the generated inventory; every published crate carries `TRADEMARK.md` beside `NOTICE` |
| [0241](0241-std-crypto-signs-with-ed25519-from-a-secret-seed.md) | `std.crypto` gains `ed25519_public_key` and `ed25519_sign` per RFC 8032, pure, from a 32-byte seed held as a `Secret`; no key pair type, so a seed cannot be paired with the wrong public key; a new key is `secrets.bytes(32)`; no timing promise |
| [0242](0242-std-fs-answers-canonical-paths-and-std-io-says-whether-a-stream-is-a-terminal.md) | `fs.canonical` follows every link and `fs.canonical_entry` keeps the last name as written; beneath a `Dir` the answer is relative and a resolution that leaves the directory is `Denied`, by one walk on every host; without a `Dir` it is an absolute host path under the host's rules; `io.is_terminal(stream)` describes the stream the run uses, never a captured one |
| [0243](0243-wzi-effects-says-where-each-effect-enters-a-function.md) | Every callable's facts carry `sources`, each effect's local entry points: a `call`, an `argument` a forwarding callee calls, the `close` of a resource the function owns, borrows `inout` or hands to a call, the `contract` of a foreign member, or a `retained` function value; none for another package's callable; recorded by the inference, stored beside the summary that callers and rename compare, and printed under each function by `wzi effects` and in hover |
| [0244](0244-the-first-preview-offers-x86-64-linux-only.md) | The first preview publishes archives for x86-64 Linux only, GNU and musl, because `wzi build` can link the compiler written in Wizzy nowhere else yet; no archive exists for Arm64 Linux, macOS or Windows; a target joins when it links and passes the same check; the owner can reverse it |
| [0245](0245-public-copy-presents-wizzy-as-finished-with-no-disclaimers.md) | Every public page describes Wizzy as finished and state of the art: present tense, capability first, no status hedge, disclaimer or warning banner, and no sentence whose only job is to say something is missing; a boundary the reader needs is a fact or an instruction; evidence discipline is unchanged; amends ADR-0183 (no list of expected losses) and ADR-0244 item 2 (no list of targets without an archive) |
| [0246](0246-an-exported-conformance-is-an-authority-boundary.md) | A conformance implementation callable through a public type and interface is an exported authority boundary, appears in the package manifest and lock, and declares `ambient` or passes a capability when it reaches host authority |
| [0247](0247-a-transferable-callback-keeps-its-effects.md) | A `transfer fn` callback parameter forwards its actual effects while admitting only a function value proved safe to copy into a task; an explicit `Caps` argument is delegated per HTTP connection |
| [0248](0248-a-refused-call-keeps-its-arguments-in-the-callers-cleanup.md) | A caller includes cleanup of the arguments it owns when a function, requirement or function-value call is refused at entry |
| [0249](0249-a-new-function-cannot-silently-retarget-a-call.md) | A new local function overlapping a home-module or prelude candidate makes unqualified direct and dot calls ambiguous; fallback still works when the local function cannot accept the call |
| [0250](0250-effect-aware-install-locks-narrow-the-prior-art-claim.md) | Flix's effect-aware package manager is prior art for effect lock files at install; Wizzy's public-clause semantic-version check is a distinct publish-time rule |
| [0251](0251-failure-reports-keep-secret-text-hidden-at-capacity.md) | Bounded text redaction covers entry errors and withholds long diagnostic strings after its capacity is reached |
| [0252](0252-task-records-share-the-guest-memory-budget.md) | Child task records, inherited call traces and scope entries share the guest memory budget |
| [0253](0253-macos-process-identities-use-their-start-time-and-boot.md) | macOS process identities use a start time and boot token so a runner can check and terminate its live child |
| [0254](0254-the-object-target-is-independent-of-the-build-host.md) | The object writer enables the target instruction set on every build host |
| [0255](0255-recorded-host-reads-are-private-typed-answers.md) | Production file reads carry private typed answers for replay |
| [0256](0256-test-samples-simulated-schedules.md) | `wzi test --schedules N` samples PCT schedules in a simulated world, replays each run and reports its seed |
| [0257](0257-project-references-use-resolved-occurrences.md) | Find references uses resolved project occurrences and follows imported symbol bindings |
| [0258](0258-a-program-graph-hash-binds-declarations-and-resolved-targets.md) | A whole-program graph key covers formatted modules, declarations and resolved function targets separately from the declaration hash |
| [0259](0259-a-private-name-grant-admits-its-resolved-addresses.md) | A private name grant admits loopback and private addresses resolved for the granted name and port |
| [0260](0260-direct-host-observations-replay-at-their-effect-index.md) | File existence, terminal status and clock readings replay as typed observations |
| [0261](0261-replaying-a-recording-preserves-its-observed-inputs.md) | A replay retains consumed inputs, including ordinary random draws |
| [0262](0262-http-exchanges-bound-framing-and-keep-request-headers-on-one-hop.md) | HTTP exchanges bound framing and keep request headers on one hop |
| [0263](0263-command-arguments-replay-at-their-observed-positions.md) | A command recording retains arguments only after a read |
| [0264](0264-direct-writes-replay-without-writing-again.md) | An opt-in recording verifies direct file writes and replays their outcomes without writing again |
| [0265](0265-rehearsals-qualify-clients-without-requiring-a-vendor.md) | Rehearsals qualify every declared compatible client without requiring a vendor or provider account |
| [0266](0266-private-studies-publish-a-validated-summary.md) | Full study validation stays private and publishes a source-bound summary under the existing release approvals |

## Researched and not taken

A rejected fork is a decision too. Each names its kill reason and the condition that would
reopen it; several were rejected *by* an ADR above rather than before it, and cite it. Two
were later taken on evidence and are listed with the record that took them, so a reader
does not learn the rejection without its reversal.

### Rejected, then taken on evidence

- **Linked foreign code.** Rejected by [ADR-0026](0026-interop-components.md): a raw
  link lets foreign code into the address space with everything in it, and three
  guarantees stop there. Taken in part by [ADR-0128](0128-there-are-two-foreign-boundaries.md)
  on owner decision D05, after ADR-0026's own reopen condition (a measured fatal
  component-model overhead) did not fire: generated, contract-checked native C-ABI
  bindings are the second foreign boundary, in the `trusted-native` evidence class, and
  the language never presents that code as proved. What stays refused is exactly what
  ADR-0026 refused: a raw link, and ordinary source that programs native pointers without
  restriction. **Reopen the raw link only if** a required library cannot be reached through
  a generated binding, with the library named and the failing contract shown.
- **Verona-style regions.** Rejected by [ADR-0032](0032-shared-acyclic.md) as a second
  memory model layered on the first, and kept as the researched growth path for shared
  graphs. [ADR-0131](0131-identity-lives-in-an-owned-graph-domain.md) takes a third route
  instead: an owned graph domain with typed generational handles, which keeps the
  ordinary heap acyclic and adds no ownership story to ordinary code. Regions remain not
  taken. **Reopen regions only if** a required program's graph cannot be expressed in an
  owned domain and needs region-confined cycles freed at teardown, with the program.

### Rejected by a decision

- **Linear channel endpoints as the default surface.** The endpoint-transfer analysis in
  [ADR-0031](0031-liveness.md) did not ship, changed the specified shared-channel model,
  and would not close task-result identity cycles. [ADR-0071](0071-identity-payloads-require-data.md)
  keeps shared channels, makes identity-owned payloads acyclic, and leaves deadlocks to
  the runtime all-blocked detector. **Revisit if** real topology evidence justifies a
  static liveness discipline; priority-annotated channels remain the researched route.
  [ADR-0132](0132-a-resource-may-move-between-tasks-atomically.md) moves eligible
  resources across a task boundary as values with one owner; it does not add endpoints.
- **Two channel kinds**: a linear `Pipe<T>` beside a shared `Channel<T>`. Two constructs
  that are secretly one, which the design's opening rule refuses. ADR-0071 keeps the one
  shared `Channel<T>` surface.
- **`Weak<T>` and a debug-mode cycle detector.** Weak references exist only to break
  cycles, and [ADR-0032](0032-shared-acyclic.md) makes cycles unrepresentable.
  A debug-only detector also means two behaviours for one program, which makes the
  guarantee untestable. **Never revisited for a runtime cycle collector**, which is
  refused outright; the growth path for shared graphs is the owned graph domain of
  [ADR-0131](0131-identity-lives-in-an-owned-graph-domain.md), not a weak reference.
- **Variadic tag calls and variadic generics.** Each is a whole language mechanism for one
  feature ([ADR-0037](0037-surface-forks.md) §3). The enum is a closed-world
  existential; **revisit if** a tag needs open user types, at which point existential
  packaging is the researched route and the enum is its degenerate case.
- **User-defined information-flow lattices.** An open lattice is a type system users must
  design ([ADR-0033](0033-information-flow.md)). Out for v0.x; the fixed 2×2 is
  one they only have to read.
- **Decoding-side queries**: `realizable(prefix, property)`, checkpoint/rollback,
  constrained emission ([ADR-0029](0029-marked-core.md)). The research is real
  (ChopChop POPL 2026; Hydra; CRANE) and the payoff lands inside an inference server's
  decoding loop, which Wizzy does not own. The verified negative result also matters:
  naive constraint masking measurably degrades model reasoning. **Revisit if** Wizzy
  ships or embeds an inference path of its own; the language-side oracle is already
  built, only the loop is missing.
- **Content-addressed code as the identity and storage model.** Unison 1.0 (Nov 2025)
  verified the adoption wall: abandoning git-native tooling is the cost.
  [ADR-0034](0034-effect-versioning.md) takes the derived `def_hash` *query*
  instead, which is the useful half without the wall.

- **A tiered JIT in `wzi run`.** Rejected by
  [ADR-0180](0180-two-engines-with-separate-jobs.md). Kill reason: warm-up, less predictable timing, a JIT
  inside every run, no standalone executable, and nothing where a JIT is not allowed. Reopen only if a real
  program needs specialization that only a running process can do.
- **A per-definition compiler cost ceiling.** Not taken by
  [ADR-0177](0177-three-kinds-of-compiler-limit.md). Kill reason: it makes a verdict from a meter, so verdicts would move with the
  checker's costs. Reopen only if hostile input escapes the structural limits.
- **Comprehensions, result builders and struct-field defaults.** Refused by
  [ADR-0178](0178-standard-library-gaps-are-decided-per-gap.md). Kill reason: a builder is `var`, `for` and `push`, and a second spelling of a
  loop has no program that needs it. Reopen if a crucible repeats expression-position collection
  building and reads materially worse.

### Rejected on the research

- **User-facing session types / MPST.** Twenty years of non-adoption with verified causes:
  endpoint linearity plus protocol IDLs are exactly the ceremony
  [ADR-0020](0020-simplicity-triple.md) refuses, flagship implementations are
  dormant, and the foundational metatheory itself was repaired in a proof assistant in
  2025 after flaws in the original subject-reduction proof: `cited`, and theirs. The
  `specified` language leaves deadlocks to its runtime all-blocked detector and offers no
  static liveness guarantee; the ceremony remains unjustified by its corpus. The MPST
  proof techniques stay useful if future topology evidence reopens that question.
- **A typestate feature.** Subsumed: value semantics already solves aliasing, the hard
  part, so state-per-type plus move plus `Result` *is* typestate
  (`open(self: ClosedFile) -> Result<OpenFile>`). A dedicated mechanism would violate
  one-mechanism-per-job. Documented as a design pattern; consider diagnostics for
  used-moved-state.
- **Choreographic programming.** Deadlock-freedom-by-construction has been proved in a
  proof assistant even with dynamic forking, `cited`, and theirs, but the guarantee
  stops at the choreography boundary and the in-process payoff is thin. **Revisit** as a
  generation-time stdlib layer if Wizzy grows a distributed story.
- **Tree-native merge as a headline feature.** Structured merge without semantics produces
  *silent* mis-merges, verified at scale (30 to 40 thousand real merges, OOPSLA 2017).
  Safe only as a compiler query whose output is re-checked by the incremental spine;
  second wave. The theory endpoint to watch is typed collaborative editing where all edits
  commute (Grove, POPL 2025), gated on structure-editing adoption.
- **Runtime IFC hybrids**: faceted values, secure multi-execution. Verified consensus:
  the runtime and memory overhead is why they never mainstreamed. The static-first stance
  ([ADR-0033](0033-information-flow.md)) fits an RC runtime; at most a
  debug-interpreter mode later.
- **Full polynomial resource analysis (RaML-class AARA).** LP-heavy, subset-restricted,
  amortized rather than worst-case, and effect-compatible AARA only reached research in
  2026. The `fip`/`fip(n)` tiers ([ADR-0032](0032-shared-acyclic.md)) deliver
  the valuable fragment first; a linear `alloc O(n)` tier is declared future scope.
- **LVars-style deterministic parallelism.** Sound but premature; simulation and replay
  ([ADR-0030](0030-deterministic-simulation.md)) carry the near-term determinism story, and
  schedule independence is an M6 decision
  ([ADR-0182](0182-scope-deterministic-leaves-the-language.md)). Keep on the shelf for a future
  `Shared`/merge-variant design.
- **SMT as the default verification path.** Verified unstable: ~2.6% of queries flip
  across seeds, and solver upgrades often make it worse (Mariposa, FMCAD 2023). A build
  that fails on Tuesday and passes on Wednesday is not a build, so SMT is an opt-in notch
  with a pinned version and the deterministic e-graph core is the default
  ([ADR-0036](0036-verification-dial.md)).

### Refused unless identity-level evidence changes

The retired [source program](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/archive/godfile-2026-09-03.md) section 8 closes these
outright. Each is bound to the record that refuses it. The only reopen condition any of
them has is the one constitution item 16 of
[ADR-0125](0125-wizzy-is-frontier-first-human-first-and-evidence-bound.md) allows: a
failing required program, a security finding, a proof conflict, or a reproducible
measurement that shows the current choice fails Wizzy's target programs or a central
guarantee. Preference, familiarity, and incumbent practice are not evidence.

- **A global cycle collector for ordinary Wizzy values.** Refused by
  [ADR-0032](0032-shared-acyclic.md) and [ADR-0131](0131-identity-lives-in-an-owned-graph-domain.md).
  Kill reason: a collector makes "RC is complete" conditional, hides identity inside
  ordinary values, and gives one program two reclamation behaviours. Reopen only on a
  required program whose cyclic structure cannot live in an owned graph domain.
- **General `async`/`await` coloring and source-level `nosuspend`.** Refused by
  [ADR-0005](0005-colorless-concurrency.md) and
  [ADR-0078](0078-contracts-use-clauses-not-closed-syntax.md), reaffirmed by
  [ADR-0125](0125-wizzy-is-frontier-first-human-first-and-evidence-bound.md) (D08).
  Kill reason: coloring splits every library in two and moves a fact the compiler already
  infers into source; a source `nosuspend` is the same fact written by hand. Reopen only
  on a measured program where inferred suspension cannot be checked at a consumer that
  requires non-suspension.
- **Component-only interop, and ordinary unrestricted native pointer programming.**
  Refused by [ADR-0128](0128-there-are-two-foreign-boundaries.md). Kill reason:
  component-only leaves no honest route to high-performance platform libraries, and
  unrestricted pointers in ordinary source put the whole address space in the trusted
  base without a contract. Reopen the first only if a component runtime meets the native
  class's measured cost on the package and interop crucible; the second never reopens,
  because the generated binding is where boundary ownership facts live.
- **Default permission prompts for normal conventional-host execution, and arbitrary
  hidden package lifecycle scripts.** Refused by
  [ADR-0129](0129-a-conventional-host-runs-open-and-a-build-runs-sealed.md). Kill reason:
  a prompt on every ordinary run trains the user to click through and moves the default
  security burden to a dialog; a hidden script runs unreviewed code at install with the
  installer's authority. Reopen only on a host whose OS permissions cannot bound an open
  run, or a required build step that a declared, sandboxed plugin cannot express.
- **Structural conformance determined by whichever functions happen to be in scope.**
  Refused by [ADR-0133](0133-an-interface-is-conformed-to-explicitly.md). Kill reason:
  an import would change what a type is, and coherence across a package graph would be
  unanswerable. Reopen only on an accepted program that explicit conformance cannot
  express.
- **Silent semantic reinterpretation.** Refused by
  [ADR-0063](0063-migration-mechanics.md) and
  [ADR-0126](0126-stability-is-earned-in-stages.md). Kill reason: the same text meaning
  two things across language levels is a breaking change that ships neither a fix nor an
  error. Never reopens; the migration law is the mechanism for every change of meaning.
- **Maintaining two complete production compilers forever.** Refused by
  [ADR-0127](0127-self-hosting-closes-the-compiler-not-the-runtime.md). Kill reason:
  every language change lands twice and the two drift; the Rust stage 0 is the auditable
  bootstrap seed, not a peer. Reopen only if the reproducible A to B to C fixed point
  cannot be reached and the failing reproduction is retained.
- **Marketing planned features as shipped.** Refused by
  [ADR-0125](0125-wizzy-is-frontier-first-human-first-and-evidence-bound.md) and bound by
  [docs/launch/claims.md](../launch/claims.md). Kill reason: public wording that outruns
  the strongest retained evidence is a false claim, and the claims test exists so it cannot
  be made by accident. Never reopens.
- **Copyleft reaching the Wizzy runtime.** Refused by
  [ADR-0141](0141-the-license-stays-permissive-and-the-name-carries-the-credit.md). Kill
  reason: `wizrt` is linked into programs users build, so a reciprocal or attribution
  obligation there lands on every program ever written in the language; Swift, LLVM and GCC
  each had to write a bespoke runtime exception to undo exactly this. Never reopens.
- **A contributor license agreement.** Refused by
  [ADR-0141](0141-the-license-stays-permissive-and-the-name-carries-the-credit.md). Kill
  reason: the only option it preserves is commercial relicensing, which the owner has ruled
  out, and it is paid for in contributors at the moment the project most needs them. Reopen
  only on an owner decision to monetize, and only before the next outside contribution.
