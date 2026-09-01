# Considerations — recovery ledger and nonnormative design review

- Updated: 2026-08-29
- Audited baseline: `9035c2e8f78ee64fa1db2b24c3bfc2ff7a6c5e8e`
  (`Implement the nonbreaking syntax-freeze tranche`), then six commits ahead of
  `origin/main`
- Purpose: preserve implementation state, confirmed defects, unfinished accepted work,
  nonnormative redesign hypotheses, and the safe order of continuation.
- Authority: this file is **not normative**. Accepted records in `docs/decisions/` and the
  specification govern until explicitly superseded. Section 5 retains design hypotheses
  and alternatives; the [foundation audit](docs/research/audit-2026-08-26-foundations.md)
  validates and corrects their evidence without making them decisions.

The project standard is literal: **no hacks, no shortcuts, and no workarounds**. A feature
is complete only when its language law is coherent, every supported backend implements the
same semantics, diagnostics teach the real rule, normative documents agree, and the full
Rust gate is green. A passing example is not evidence that a contradictory design is sound.

---

## 1. Safe resume state

At the audited baseline the implementation checkpoint had passed:

```powershell
cargo fmt --all
cargo clippy --all-targets -- -D warnings
cargo test
```

No `Desc`/descending-order implementation existed at the interrupted baseline. An internal
`Map`/`Set` ordered-table
refactor was considered after the checkpoint, but its patch did not apply and therefore
made no filesystem change. Do not assume either piece of work is partially present.

The pause itself happened during prose work, not in an unstaged Rust implementation. The
post-baseline worktree contained this rewritten ledger and
`docs/research/ai-era-native-plan.md`. The AI-era plan is a separate queued investigation.

Before resuming in a new context, inspect the actual state rather than requiring the
baseline hash to remain current:

```powershell
git status --short --branch
git rev-parse HEAD
cargo fmt --all --check
cargo clippy --all-targets -- -D warnings
cargo test
```

Preserve later user changes. A handoff that requires its own baseline hash to remain HEAD
would invalidate itself as soon as a correction is committed.

### Normative discipline

1. Read `AGENTS.md`, then the relevant accepted ADRs and spec chapters in full.
2. Never edit an accepted ADR into a different decision. Add a superseding ADR and put a
   correction note on the old record.
3. Keep representation-aware runtime work behind `Value`/`Heap`; both evaluator backends
   must agree wherever both are supported.
4. Do not weaken, delete, or special-case a test to make a change pass. Fix the underlying
   law and add the smallest tests that would have caught it.
5. Commit only at a green, coherent checkpoint. Documentation-only contradiction repairs
   and semantic implementation changes should normally be separate commits.

---

## 2. Completed baseline and current recovery work

The old version of this handoff said only two of ADR-0043 through ADR-0068 were
implemented. That is no longer true.

### Earlier checkpoints

- ADR-0043: prefix `try` consumes one unary operand.
- ADR-0045: `return`, `break`, and `continue` are `Never`-typed expressions.
- A prior shortcut audit removed lint suppressions, discarded structured data, silent
  fix fallbacks, duplicated layout mechanisms, and other implementation shortcuts. Its
  record is `docs/research/audit-2026-08-26-shortcuts.md`.

### Commit `9035c2e`

The nonbreaking syntax-freeze tranche implemented and tested:

- **ADR-0053 — line continuation.** Leading and trailing `.`/`?.` continuations parse;
  the formatter emits the canonical leading form; the REPL buffers incomplete entries.
- **ADR-0051 — ranges as values.** `Range` is a real checked/runtime value in both
  backends, remains lazy in `for`, and participates in the intended structural traits.
- **ADR-0049 — callable fields.** Dot-call resolution distinguishes callable fields,
  noncallable fields, and UFCS candidates, with a real ambiguity diagnostic.
- **ADR-0047 — answerable unused bindings.** `_name` intentionally suppresses the
  unused-binding diagnostic.
- **ADR-0044 — multiline strings.** Triple-quoted strings implement interpolation,
  escapes, indentation stripping, formatting, and round-trip tests.
- **ADR-0065 — type syntax.** `T?`, named empty collection constructors, removal of
  `[:]`, formatter normalization, and nested-optional exceptions are implemented.
- **ADR-0058 — finite Float operational semantics.** Non-finite literals/results are
  rejected or panic consistently, conversions and rendering are tested, and both
  backends agree. ADR-0069 in the current worktree resolves the later signed-zero
  `Eq`/`Ord` contradiction before further ordering machinery.
- **ADR-0067 — `Set<T>` and `Deque<T>`.** Checking, runtime values, traits, iteration,
  APIs, rendering, examples, and differential backend tests landed. The current recovery
  corrects the false complexity premises and states Deque's end operations as amortized.
- **ADR-0056 — shut syntax diagnostics.** Reserved/shut punctuation receives deliberate
  teaching diagnostics rather than generic parser fallout.
- **Fixture extraction.** Hundreds of embedded `.wzi` programs moved into reachable
  fixture files with taxonomy and integrity checks, making formatter/migration coverage
  materially stronger.
- **Parser-depth root fix.** Excessively deep binary and `else if` input is consumed into
  one marked error subtree and produces one nesting diagnostic without overflowing the
  host stack. Tests were added; nesting limits were not raised and failures were not
  hidden.
- **Documentation corrections.** Several spec/ADR vocabulary and implementation-state
  mismatches found during the tranche were corrected.

The change was formatted, lint-clean under `-D warnings`, and test-clean before commit.

### Earlier recovery checkpoint (subsequently completed)

The resumed review found defects that the baseline gate did not exercise. At that
checkpoint, the worktree implemented these corrections and passed the full debug, release,
lint, formatting, fixture, differential, corpus, and whitespace gates on 2026-08-26. It
was one coherent, uncommitted checkpoint:

- restored the complete ADR inventory and made the index/file set an exact tested
  invariant;
- made nested closures and `spawn` callback boundaries escape boundaries, with returned-
  closure and concurrent-callback regressions;
- replaced nominal-ID trait-cycle acceptance with a finite fixed point over generic
  parameter requirements;
- deferred signature Map/Set/bound obligations until every module's nominal fields are
  populated, removing declaration-order-dependent trait legality;
- made List slicing dispatch on the inferred `Range` value in the checker, evaluator, VM,
  assignment, nested write-back, and inout paths;
- implemented ADR-0057's unit boundary: `String.len()` counts code points, `byte_count`
  counts UTF-8 bytes, and `slice`/`byte_slice` name their units; String brackets and writes
  explain the permanent boundary rather than carrying an unbounded migration;
- restricted callable-field fixes to exact punctuation/name spans and filtered candidates
  by declaration shape without deleting comments, labels, `&`, or layout;
- moved legal Map/Set keys to a flat arena with iterative conversion, comparison, hashing,
  rendering, reconstruction, and cleanup, while compacting reconstructed subkeys so a tiny
  nested collection cannot retain an unrelated giant parent arena;
- made percent formatting scale the decimal representation without manufacturing an
  infinite host Float;
- moved every recursive runtime payload behind `Heap<T>` and made last-owner destruction
  iterative for acyclic graphs, with a 120,000-level mixed-payload proof on a 512 KiB
  stack;
- replaced copied List slices with `WzList` storage windows, including COW detachment,
  resizing normalization, hidden-window laws, self-aliasing replacement, and evaluator/VM
  writeback parity;
- hardened fixture policy against raw or escaped-string embeddings—including encoded
  newlines—and fake `include_str!` references;
- isolated `wzi serve` integration projects so parallel all-target test binaries cannot
  delete one another's input;
- repaired malformed Unicode in new user-facing diagnostics and made their assertions
  exact enough to catch the encoding failure;
- made bitwise diagnostics admit that ADR-0056's named functions were accepted but not yet
  implemented; the functions subsequently landed under ADR-0073; and
- corrected stale Range, collection, explanation, complexity, roadmap, and status prose.

The exact gate evidence for that checkpoint is recorded in
[`docs/research/audit-2026-08-26-foundations.md`](docs/research/audit-2026-08-26-foundations.md).
The debug and release all-target suites were rerun after the last source correction, and an
independent post-fix review found no additional confirmed defect in the diff. No commit was
created by this recovery pass.

The adversarial boundary at that checkpoint mattered. Its destruction proof covered
**acyclic** value graphs, while identity-owned channel messages and task results could
still create RC cycles. ADR-0071's `Data` boundary subsequently closed both paths;
stack-safe compiler/runtime work and ADR-0070's input-local transactional probes closed
the recorded host-stack and callable-viability gaps. The current remainder is maintained
in the syntax-lock handoff, not hidden in this historical checkpoint.

### `Deque` versus `Desc` — resolved by ADR-0077

They are not two implementations of one data structure:

- `Deque<T>` is a double-ended sequence with efficient operations at both ends.
- `Desc<T>` is an order-transforming key wrapper: `Desc(x)` compares in the
  reverse direction, primarily for one component of a compound sort key.

The naming concern was weighed before implementation, but it supplied no new program or
prototype satisfying accepted ADR-0048's revisit clause. ADR-0077 keeps `Desc`, represents
it as an ordinary one-payload nominal value, and makes only its reversed `Ord`
compiler-known. `Deque` remains unrelated.

---

## 3. Audit scope and evidence

The durable result is
[the foundation audit](docs/research/audit-2026-08-26-foundations.md). It distinguishes
reproduced defects from normative contradictions, unfinished accepted work, and design
hypotheses. Where the interrupted text below disagrees with that report, the report is the
corrected evidence record; neither document overrides an ADR.

Three independent read-only passes covered:

- syntax, readability, constructors, dispatch, traits, collections, strings, imports,
  naming, formatter and migration design;
- effects, capability security, memory, resources, concurrency, liveness, information
  flow, verification and the formal core;
- accepted ADRs versus normative spec, design prose, roadmap, examples and current Rust
  implementation.

The audit also searched production code and documentation for literal `HACK`, `FIXME`,
`TODO`, workaround/placeholder language, lint suppressions, panic assumptions, duplicated
mechanisms and intentionally hidden behavior. Most current placeholders are openly phased
architecture, not silent workarounds. The exceptions that violate a promised law are listed
below.

Primary research anchors for the next context:

- Scala capture checking and System Capless distinguish capability identities, capture
  sets, reach capabilities and polymorphism:
  <https://docs.scala-lang.org/scala3/reference/experimental/capture-checking/basics.html>
  and <https://arxiv.org/abs/2509.07609>.
- OxCaml modes track locality, uniqueness, linearity, portability, contention and
  statefulness as separate axes:
  <https://oxcaml.org/documentation/modes/intro/>.
- DRF-à-la-Mode adds portability/contention machinery to prove data-race freedom rather
  than inferring it from value semantics alone:
  <https://popl25.sigplan.org/details/POPL-2025-popl-research-papers/23/Data-Race-Freedom-la-Mode>.
- Frame-limited/drop-guided reuse is the relevant correction to early Perceus reuse:
  <https://www.microsoft.com/en-us/research/wp-content/uploads/2023/07/flreuse.pdf>.
- Deadlock-free session work needs protocol/topology evidence, not endpoint linearity
  alone: <https://arxiv.org/abs/2103.14481>.
- IEEE total ordering intentionally disagrees with ordinary float equality for signed
  zero; Rust documents that incompatibility directly:
  <https://doc.rust-lang.org/stable/core/primitive.f64.html#method.total_cmp>.
- Unicode distinguishes code points from user-perceived grapheme clusters:
  <https://www.unicode.org/reports/tr29/>.
- Python's accepted template-string model preserves static strings, typed interpolation
  values, source expressions and format specifications for safe processing:
  <https://peps.python.org/pep-0750/>.
- Information-flow systems track labels on values and a program-counter label; authority
  capture alone is not a taint analysis:
  <https://www.cs.cornell.edu/jif/doc/jif-3.3.0/label_checking.html>.

---

## 4. Root defects and contradictions

This was the interrupted audit's working list. It includes confirmed defects, real
cross-record contradictions, and several redesign arguments that do **not** satisfy the
governing ADR's revisit clause. The durable audit corrects the overstatements. Do not turn
an item here into implementation merely because it has an `F` number. If a repair changes
an accepted normative choice, it needs new evidence and a superseding ADR.

### P0 — resolve before extending the affected subsystem

#### F01. `Float` violated `Ord`/`Eq` compatibility — resolved

At the audited checkpoint, `docs/spec/03-types.md` said `-0.0 == 0.0` while
`docs/spec/10-traits.md` said `-0.0 < 0.0`. Runtime equality used numeric `f64` equality
while ordering used an IEEE `totalOrder` bit key in `crates/wizc/src/interp/value.rs`.

That breaks the required law `compare(a, b) == Equal` iff `a == b`, and invalidates
generic ordered algorithms, `min`/`max`, sorting, and any reverse-order wrapper. The
smallest repair was numeric finite ordering in which both zeros compare equal, while
preserving the sign bit for rendering. ADR-0069 explicitly supersedes the conflicting
clauses in ADR-0018 and ADR-0024. Scalar finite-bit-class, aggregate, stable-sort,
first-on-tie `min`/`max`, and backend-differential law tests now hold the repair.

#### F02. The effect system described three different models — resolved by ADR-0080

ADR-0080 selects one full nominal capture summary and makes `uses` its authority
projection. The checker now carries nominal identity, provenance, behavior facets, and an
explicit unknown/top fact through inference, checking, explanations, determinism, and
generated capability reports.

- ADR-0023 says the internal effect is a set of **capability values** a body may use.
- ADR-0037 says `uses` is only **ambient authority**, and handed capabilities, channels,
  and `Shared` mutation are effect-free.
- `docs/formal/core.md` models sets of **capability kinds**.
- The audited compiler implemented global textual effect labels (`EffectId`), not capture
  identities or full capture summaries.

The old model therefore could not make “bare signature = pure,” query memoizability, and
capability reports mean the same thing. ADR-0080 and its implementation separate ambient
authority from state, suspension, determinism, termination, portability, provenance, and
uncertainty. Capability values, `Shared`, query functions, and stored effect rows remain
later features built on that one summary rather than exceptions to it.

#### F03. Capability values were not expressibly unforgeable — resolved by ADR-0081

`pub opaque` nominal types seal representation and construction without a capability-only
exception. The parser, resolver, checker, formatter, project queries, and both execution
backends enforce that boundary.

At the audited checkpoint, `docs/design/authority.md` said a capability was an ordinary
struct with a private constructor, but the module/type surface could not express a public
nominal type with sealed construction. That made the proposed security layer unwritable
without a compiler-only exception.

ADR-0081 supplies the required general abstraction mechanism. Runtime capabilities can
therefore use ordinary opaque nominal types; one-off compiler structs remain forbidden.

#### F04. `debug.trace` was a proposed hidden effect — resolved by ADR-0080

There is no effect-exempt guest intrinsic. A future guest trace is ordinary nominal
authority; compiler-host tracing remains outside guest semantics.

ADR-0018 and `docs/design/effects.md` exempt observable tracing from effects even though
ADR-0008 says the displayed set is complete and the formal theorem says an empty set
performs no effect. This is exactly the kind of blessed shortcut the project forbids.

Give tracing a real `debug.trace` effect/capability, make it a host/tool operation outside
guest semantics, or remove it. Presentation may fold the effect; semantics may not lie.

#### F05. Channel endpoint/resource design is internally unwritable

**Resolved by [ADR-0071](docs/decisions/0071-identity-payloads-require-data.md).** The
shared `Channel<T>` surface remains, identity-owned payloads require structural `Data`,
and the endpoint/static-liveness parts of ADR-0031 are explicitly superseded. The
all-blocked detector remains the liveness mechanism.

ADR-0031 replaces `Channel<T>` with linear `Sender<T>`/`Receiver<T>`, returns them in a
tuple, lets `split(n)` produce many senders, and transfers endpoints into spawned work. The
resource law forbids resources inside tuples, Lists, Tasks, Channels, and closure captures.
The current compiler/spec still implements one cloneable reference-semantic `Channel<T>`.

Linearity also prevents leaks/double-close; it does not by itself prove protocol fidelity
or deadlock freedom. More decisively, a task can receive its own `Task<T>` handle and
return it inside `T`, so endpoint linearity does not close the runtime's RC graph.
This was the evidence that required ADR-0031 to be superseded; the current decision no
longer makes the implementation or deadlock-freedom claims challenged here.

#### F06. Resource composition was a list of compiler exceptions — resolved by ADR-0082

Linearity, partial moves, `Copy`, and cleanup propagate structurally through products,
variants, generics, collections, iteration, every exit path, cancellation, and panic. The
runtime preserves the primary failure and records cleanup failures as suppressed details.

The audited implementation rejected resource arguments in generic functions, allowed
them through compiler-known `Some`, `Ok`, and `Err`, and could not make ordinary tuples or
collections linear from their contents. That contradicted the ordinary-enum model and
helped cause F05.

ADR-0082 installs the root mechanism: structural multiplicity propagation plus explicit
`Copy` bounds. Named constructor exceptions remain unacceptable.

#### F07. The immediate callback escape hole is repaired; portability remains a design axis

The baseline escape walk counted a direct callback call inside `spawn` or a nested closure
as synchronous use in the current function. A higher-order function could therefore spawn
the same callback twice while it retained a caller's mutable cell. Returned closures had
the same retention hole.

The current repair treats nested closures and spawned work as escape boundaries, and both
counterexamples are fixtures. That closes the reproduced path under today's closure model.
A future first-class transfer/capture model still needs portability or sendability in
addition to lifetime escape; the local repair is not evidence for every future DRF claim.

#### F08. The formal core is an executable relation — held by ADR-0085

The Core now gives syntax, static judgments, machine state, elaboration obligations, and
transitions for calls, tasks, channels, cancellation, scope exit, resources, cleanup,
panic, driver effects, and termination. `docs/formal/core-index.md` maps every definition
and T1–T7 premise to executable evidence, and a test rejects missing rules, fixtures, or
surface forms.

T1–T7 are therefore `specified`, not `argued` or `mechanized`. The earlier audit correctly
withheld theorem claims while the relation was incomplete; it is not evidence of proofs
now.

#### F09. Shared acyclicity misses closure captures — resolved by ADR-0071

The audit found that ADR-0032's original transitive payload rule could not see a closure
environment. A closure stored in a future `Shared` could capture that same `Shared`,
forming the exact RC cycle the rule claimed to prevent.

ADR-0071 now supplies one structural rule for every identity-owned payload: it must be
`Data`, and functions, channels, tasks, resources, and future identity-bearing types are
not `Data`. The checker enforces that boundary for written and inferred `Channel<T>` and
`Task<T>` shapes. A future `Shared<T>` inherits the same requirement, so this finding and
the two shipped cycle paths are closed without capture-aware function types.

#### F10. `where` and `@nosuspend` conflicted with the closed ledger — resolved by ADR-0078

Contracts use future `requires`/`ensures` clauses; non-suspension is inferred. `where` and
`@` remain shut.

ADR-0036 commits refinement syntax using `where`; ADR-0056 permanently closes `where` and
incorrectly attributes that closure to ADR-0024. ADR-0018 proposes `@nosuspend`; ADR-0056
permanently shuts `@`, and ADR-0047 rejects annotation/suppression syntax generally.

This requires explicit supersession, not prose cleanup. Resolve Q07, then align the lexer,
reserved ledger, vision, roadmap, ADR notes and teaching diagnostics.

#### F11. The recorded `String.len()` transition is closed before release

ADR-0057 changes the meaning of the exact spelling `s.len()`, and ADR-0063 requires an
error-only transition when an older accepted release exposed the previous behavior. No
release tag, published artifact, or acceptance program established byte-count semantics,
so ADR-0104 closes the planned transition without manufacturing a compatibility epoch.
`String.len()` now counts code points; `byte_count()` names bytes, and String brackets
diagnose the named `slice(range)` and `byte_slice(range)` replacements permanently.

#### F12. Constants had incompatible naming laws — resolved and implemented

ADR-0021/spec 09 require top-level `let` names in `UPPER_SNAKE_CASE` via a formatter
warning. ADR-0047 forbids unanswerable naming warnings. ADR-0055 makes values broadly
`snake_case` hard errors. One declaration currently has mutually exclusive required names.

ADR-0074 supersedes the uppercase convention: top-level `let` uses ordinary value-case.
ADR-0075 defines the exact naming grammar and project-transaction rename law. Semantic
occurrence indexing, revision-stamped workspace edits, exact diagnostics, LSP rename,
atomic `wzi fix` migration, and canonical corpus filenames are implemented and gated.

#### F13. Pattern parameters have no stable call labels — resolved and implemented

Argument labels are the parameter's public name, but ADR-0046 allows a tuple or struct
pattern where no single parameter name exists. Defaults and first-parameter UFCS have the
same hole. Replacing `pair` with `(x, y)` must not silently change a public call API.

ADR-0072 makes a plain-name parameter's name its optional label and makes wildcard or
composite patterns positional-only. Parameter binder patterns and those label rules now
run through the checker and both execution backends.

#### F14. “Ordinary” constructor values lost constructor rules — resolved by ADR-0079

Direct resolved calls retain labels/defaults/shorthand. A stored structural function value
is positional and exact-arity, with no hidden call-interface metadata.

Constructors are described as ordinary first-class functions, yet labels and ADR-0050
shorthand are constructor-only. If `let make = User`, the function type currently has no
way to retain required labels or shorthand behavior. Define labeled function-type
semantics or stop calling constructors ordinary values. This belongs with Q10/Q11.

#### F15. Collection construction is four privileged generic applications — resolved by ADR-0079

General all-or-none `callee<T...>(args...)` is the one explicit application form. Its
parser, checker, formatter, and both execution backends now use that single form.

Only `List<T>()`, `Map<K,V>()`, `Set<T>()`, and `Deque<T>()` may apply explicit type
arguments in expression position; `f<Int>()` is forbidden. This is four parser/checker
exceptions caused by the absence of one general mechanism, and generic user code has no
escape when inference is insufficient.

Resolve Q11: general explicit type application should make collection construction an
ordinary call. Do not add `Heap<T>()` as a fifth exception.

#### F16. Recursive structural-trait closure is repaired

The baseline treated a repeated nominal struct/enum ID as success even when the recursive
occurrence had different type arguments. The current checker instead solves a finite
greatest fixed point whose formulas state each declaration's requirements on its generic
parameters. A transformed recursion that reaches `Float` is rejected for `Hash`, while
lawful growing polymorphic recursion still terminates. Any future monomorphization
restriction remains a separate backend decision.

#### F17. Effect namespaces are text-global and open-ended authority — resolved by ADR-0080

The compiler keys each effect by its declaring module and declaration, resolves imports
and aliases to that nominal identity, and records exact public namespace membership.
Unrelated modules may own equal-spelled paths without sharing authority.

The audited text-global implementation made roll-ups open grants: adding a child could
silently broaden old source, launch flags, and public promises. ADR-0080 replaces that
model with nominal identity and exact facets. Package-level compatibility acknowledgement
belongs to the manifest phase.

#### F18. Public effect ceilings must stay distinct from actual authority — resolved by ADR-0080

ADR-0008 requires the complete true set; ADR-0034 allows public functions to reserve
unused effects. ADR-0034 already distinguishes that declared compatibility ceiling from
inferred actual use, and the roadmap requires tooling to display both. The remaining audit
is whether every interface and manifest preserves that distinction rather than flattening
them.

Keep the inferred/manifest capture set tight and label a declared ceiling as a ceiling.
Inputs to `def_hash` are a separate compatibility contract and need their own finding and
tests; they are not evidence that ADR-0034 lacks this split.

#### F19. The formal mark rule can under-report authority — resolved in law by ADR-0080

ADR-0029 requires a mark to retain unknown effect provenance. The full capture summary and
Core mark rule now preserve concrete nominal identities, provenance, behavior facts, and
unknown/top. Capability reporting declines to present uncertain reachability as certain.

The audited implementation had only concrete textual `EffectId`s and an `unsound` report
flag. That was useful evidence but not a sound summary; ADR-0080 replaces it with the one
summary used by checking, explanations, formal judgments, and reports.

#### F20. Component interop does not preserve information-flow labels automatically — resolved by ADR-0084

An uncertified component conservatively joins retained inputs, declared internal
sources/imports, and the call's program-counter label. Narrowing requires a checked flow
certificate.

Wasm components preserve import-based authority boundaries, but WIT/Canonical ABI values
do not carry Wizzy taint/provenance. Opaque foreign code may retain, transform, and return
secret input. ADR-0026's static IFC claim is therefore false.

Resolve Q16. Honest options are conservative output taint, certified/instrumented
components, or an explicit IFC boundary. Sandboxing and noninterference are different
guarantees.

#### F21. Information-flow labels are public compatibility facts — resolved by ADR-0084

ADR-0038/0040 make inferred labels hover-only and version only asserted labels. If a
public return changes from public to secret, callers stop type-checking regardless of
whether the producer wrote an annotation. Serialize and diff public flow summaries in
module interfaces; source omission may remain ergonomic.

#### F22. ADR-0033 conflated authority with taint and added an unanswerable warning — resolved by ADR-0084

Capability capture says what an operation can reach; it does not label each value or track
implicit flow through the program counter. ADR-0033's coexistence warning knowingly fires
on correct programs and offers no in-language resolution, contradicting ADR-0047.

Remove the heuristic until a precise flow/declassification design exists. Resolve Q17
before making security claims.

#### F23. Complexity evidence contains false premises

- BFS with a `List` plus a monotonically increasing head index is still O(V+E); its real
  defect is retained prefix/storage and the wrong abstraction, not quadratic time.
- A binary heap implemented over `List` gives O(log n) push/pop; absence from the prelude
  does not make Dijkstra/top-k complexity unattainable.
- Set union was expressible using Map and loops; it was verbose and semantically indirect,
  not unwritable.

ADR-0067/0068 now carry explicit evidence corrections without changing their accepted
decision or pretending the original premises were true. Future catalogue work must keep
distinguishing “cannot express the bound,” “can implement the structure,” and “the
structure belongs in the standard surface.”

#### F24. Complexity promises need precise contracts

`Deque` growth on `VecDeque` is amortized O(1), not worst-case O(1). Current ordered `Map`
removal shifts entries and rewrites indices; `Set` removal searches then shifts, both O(n).
Map and Set duplicate one ordered-hash job.

State `Deque` operations as amortized O(1). No accepted worst-case or amortized O(1)
Map/Set removal contract was found, so a tombstone table is a candidate implementation,
not a direct correctness repair. Specify the intended contract and benchmark churn before
choosing representation; any refactor must preserve update-in-place, remove/reinsert order,
collision/equality behavior, value semantics, and both-backend agreement.

#### F25. Range and optional documentation was reconciled with implemented semantics

- ADR-0051 now distinguishes exclusive `start >= end` from inclusive `start > end`, so
  `5..=5` is the recorded one-element range.
- `T??` is already the `??` token, so nested optional canonicalizes to `Option<T?>`, and
  optional function types retain explicit `Option<...>` where `?` would be ambiguous.

The ADR/spec/status prose now records those rules. The implementation was not changed to
match the former bad sentence.

#### F26. `sort_by_key` failure/evaluation semantics — resolved by ADR-0077

Keys are evaluated exactly once, front-to-back, before mutation. The callback may carry
effects and suspend. Failure leaves the list order unchanged but does not roll back
external effects. The stable decorate-sort-undecorate implementation is in the Wizzy
prelude, while only `Desc`'s reversed derived order is compiler-known.

#### F27. `Set`/`Deque` rendering needs usability evidence

Runtime output uses `Set([1, 2])` and `Deque([1, 2])`, while only zero-argument typed
constructors are specified. Either add ordinary iterable constructors through Q11 or use a
different debug rendering. `Show` promises a text form, not source round-tripping, so this
is not a direct law violation. Keep it as an API/usability question until examples show
which rendering readers actually mistake for supported construction.

#### F28. Stale accepted-design contradictions remain in prose

After the owner decisions above, audit and align at least:

- ADR-0031 endpoints versus spec 03/spec 11/current `Channel` implementation — resolved
  by ADR-0071; retain it in the matrix as a superseded edge;
- ADR-0032 no-cycle design versus Weak/debug-cycle-collector text in memory/concurrency,
  examples and roadmap;
- ADR-0026 component-only interop versus `unsafe`/top-authority text in authority docs;
- ADR-0037 capture semantics versus ADR-0023/0039, effects/concurrency docs and Shared
  examples;
- ADR-0064's tag-protocol correction is already present in ADR-0037/spec 08; keep it in
  the matrix as a resolved edge rather than reopening it;
- ADR-0055 naming versus ADR-0021/spec 09;
- ADR-0036 refinements versus ADR-0056's reserved ledger.

Do this with a contradiction test or indexed status table where practical; memory is not a
consistency mechanism.

---

## 5. Design hypotheses and genuine dependency decisions

The interrupted audit called all of the following “owner decisions.” That was too broad.
Some are genuine contradictions with no coherent current answer; many others reopen an
accepted choice using an alternative its ADR already considered. Recommendations here are
neither owner approval nor new evidence.

Before asking or deciding one, read the governing ADR's `Revisit if` section and attach the
required program, prototype, benchmark, threat, or operational failure. In particular Q01,
Q02, Q07–Q09, Q12–Q14, Q16, and Q18–Q19 cannot be reopened on taste alone. Genuine
cross-record contradictions—effects, channel/resource composition, and the reserved
ledger—still require superseding ADRs before implementation.

### Q01. What is Wizzy's general trait/conformance/dispatch mechanism?

This is the largest root decision. ADR-0024's automatic structural traits, arbitrary
in-scope UFCS functions, compiler-known iteration, automatic JSON, special constructors,
special reverse ordering and deferred tag/error protocols are all downstream symptoms of
not having one stable way to associate behavior with a type.

Recommended direction:

- compiler-generated implementations remain available but semantic commitments are
  explicit, e.g. `derives Eq, Hash`;
- conformance is nominal/coherent and attached to a defining module or explicit extension,
  never changed by an unrelated import;
- dot syntax remains, but candidate lookup is stable rather than ambient;
- protocols may have user implementations under coherence/orphan rules;
- design `Iterable`/`Iterator` through that mechanism before privileging more containers.

This lets ordering wrappers, codecs, templates, conversions and iteration become ordinary
library facilities. It also prevents accidental `Show` of secrets and accidental wire/order
semantics after adding a field.

### Q02. Ordering model — resolved by ADR-0077

Keep `Deque<T>`; it is unrelated. Stable `sort_by_key` plus `Desc<T>` remains the accepted
lean key-wrapper model. Keys run once, front-to-back, before mutation; callbacks may carry
effects and suspend. A future coherent user-trait system can move the one reversed-order
implementation into ordinary library code without changing this source surface.

### Q03. What are the numeric types and panic boundary?

The immediate signed-zero choice is held by ADR-0069: numeric equality and finite numeric
order treat both zeros as equal, while `Show` preserves their representation.

Larger design:

- finite checked `Float` as the friendly default plus an explicit raw IEEE type; or
- IEEE `Float64` plus lawful `Finite<T>`/`Total<T>` wrappers.

Also decide how robust programs recover from overflow, indexing and floating-domain
failure. Calling every such condition a bug conflicts with input-dependent numerical and
server workloads. Possibilities are checked APIs returning `Result`, a tracked panic
facet, or explicit trusted boundaries.

### Q04. What does `uses` mean, and what separately proves purity/query safety? — answered

[ADR-0080](docs/decisions/0080-uses-projects-nominal-captures.md) accepts the two-level
model below: `uses` projects nominal authority; referential determinism and query safety
are derived from the full capture summary.

Recommended two-level model:

- the core tracks capability-relative captures with identity and facets such as ambient
  authority, state, suspension, nondeterminism and portability;
- source `uses` is a canonical, machine-maintained projection of externally relevant
  authority, not falsely the entire definition of purity;
- query eligibility is a separately derived predicate requiring referential determinism
  and excluding mutable/suspending/nondeterministic captures;
- function/data types retain capture information needed for storage, return and spawn.

If the owner insists on one visible set, it must honestly include state/suspension and
handed capabilities. Do not call “no ambient authority” pure.

### Q05. What concurrency guarantee should channels provide?

**Answered by [ADR-0071](docs/decisions/0071-identity-payloads-require-data.md):** ordinary
shared, closeable channels; structured scopes; a runtime all-blocked detector; and no
static deadlock-freedom claim. `Data` is the separate memory boundary and does not pretend
to be a protocol theorem.

Choose among:

1. ordinary closeable channels + structured scopes + runtime deadlock detection;
2. linear endpoints for leak/protocol ownership, without claiming deadlock freedom;
3. session/protocol types plus a topology/priority discipline that actually proves
   progress/deadlock freedom.

Then design endpoint composition, fan-in, transfer through spawn, select/fairness,
cancellation atomicity and buffered ownership coherently with Q06. Do not claim an
acyclicity theorem from endpoint linearity alone.

### Q06. How far does the mode/multiplicity system go? — answered for pre-package work

[ADR-0082](docs/decisions/0082-linearity-is-structural.md) accepts structural linearity,
partial moves, `Copy`, and derived cleanup for ordinary products and collections. Other
future mode axes remain separate decisions.

Recommended foundation: structural modes inferred on bindings and propagated through
generic products, with at least linearity/affinity, locality/escape, uniqueness, and
portability/contention kept conceptually separate. Programmers should see only semantic
resource obligations; optimizer uniqueness stays inferred and non-rejecting.

Minimum viable alternative: explicit `T: Data` versus `T: Resource` generic bounds plus
linear products/containers. It is less general but still removes `Some`/`Ok`/`Err` magic.

The verified RC counterexamples establish a narrower immediate requirement regardless of
the larger mode design: every identity-owned payload needs a structural `Data` boundary.
`Data` excludes functions, tasks, channels, resources, and future shared/actor/opaque
identities transitively. Requiring both `Channel<T>` and task results to satisfy it is the
smallest current route to a local heap-stratification proof; using `Eq` as a proxy would
couple memory safety to an unrelated behavioral trait.

That immediate requirement is now decided by ADR-0071. The broader linear-product and
mode-design question remains open; it is no longer needed to repair the shipped identity
graph.

### Q07. Is the punctuation/reserved ledger permanent? — answered for the conflicts

[ADR-0078](docs/decisions/0078-contracts-use-clauses-not-closed-syntax.md) keeps `where`
and `@` shut, uses `requires`/`ensures` for contracts, and infers non-suspension without an
annotation. The unrelated raw-string and ledger hypotheses below do not meet their
governing ADRs' revisit clauses.

Concrete conflicts already require reopening it. Decide:

- keep `where` for refinements or supersede ADR-0036;
- replace `@nosuspend` with ordinary syntax or reopen `@`;
- allow a small orthogonal raw-string form for regexes, paths and generated/self-hosted
  source;
- treat the ledger as current allocation subject to evidence, rather than a permanent
  constitutional ban.

Recommendation: reserve only what has an accepted design, teach clearly about currently
unavailable syntax, and stop promising that an infant language will never need attributes,
representation controls or raw literals.

### Q08. What does text iteration/counting mean?

ADR-0057's `chars() -> List<String>` allocates one string per code point and is not a
foundation for compilers/systems work. Unicode code points are not user-perceived
characters; grapheme rules evolve with Unicode data.

Recommended model:

- `String` is valid Unicode text;
- add `CodePoint`/`Rune` as a scalar value type;
- `code_points()` is lazy; graphemes are a Unicode-library iterator;
- provide explicit `byte_count`, `code_point_count`, and `grapheme_count` rather than an
  ambiguous universal `len`;
- add an explicit `Bytes`/buffer type and byte slicing;
- document complexity and avoid APIs that turn repeated scans into accidental O(n²).

### Q09. How much naming is grammar versus enforced style?

Recommended split:

- leading case where it disambiguates grammar (variant/type versus binder/value) is a
  hard language rule;
- constants have one explicit convention—likely `UPPER_SNAKE_CASE` if retained;
- internal underscores/acronym spelling is formatter/linter policy, not a type error,
  unless every valid scientific/protocol name and foreign boundary has a clean answer;
- do not invent suppression directives to rescue an overbroad hard rule.

### Q10. Are parameter patterns part of the public call interface? — answered

ADR-0072 makes plain-name parameters optionally labeled and composite/wildcard parameters
positional. ADR-0079 keeps labels/defaults on direct resolved calls only; stored structural
function values are positional and exact-arity.

Options:

1. require an explicit external label plus internal pattern;
2. allow destructuring only for unlabeled closures/private functions;
3. keep public parameters as names and destructure in the body.

Also decide default expressions, first-parameter UFCS, documentation names and constructor
function labels. Recommendation: preserve a stable explicit external name wherever calls
are labeled; patterns are internal binding syntax.

### Q11. Do expressions support general explicit type application? — answered

ADR-0079 accepts exactly the all-or-none `callee<T...>(arguments...)` form described
below. Its implementation and direct/stored-call boundary are held by checker and
cross-backend fixtures.

Recommendation: yes—one `callee<T...>(args...)` mechanism with ordinary arity/inference
rules. Collection constructors then cease to be compiler syntax, constructor values retain
ordinary function behavior, and future `Heap`/codecs do not add exceptions. The parser
must resolve `<` without whitespace hacks; specify the grammar deliberately.

### Q12. Are import aliases mandatory?

ADR-0052's `import std.io as io` repeats the visible last path segment and permits a
misleading alias. Recommendation: bind the last segment by default; require `as` only for
collision/intentional renaming. Keep imports explicit and non-globbing.

### Q13. Which boolean spelling best serves human readability?

ADR-0054 chose `&&`/`||` primarily for familiarity. The project explicitly does not
optimize for adoption. Re-evaluate `and`/`or` as readable control-flow words while keeping
`!` or choosing `not` consistently. Bitwise operations are already named functions because
`&` and `|` have other jobs, so operator availability does not decide this.

### Q14. Which construction and variant shorthand survives? — answered

ADRs 0050, 0076, and 0079 keep direct struct field shorthand, local/prelude bare variants,
qualified imported variants, and the positional stored-function boundary. The alternative
recommendation below is retained as audit history, not current law.

`User(id, name)` looks positional although it binds fields by matching local names, which
weakens labeled-construction readability. Module-wide bare variants can become ambiguous
when a new local enum adds `Ok`, changing distant resolution.

Recommended default: explicit `User(id: id, name: name)` construction, concise shorthand
in patterns, qualified variants for stable APIs, with expected-type shorthand considered
later only if it is local and unambiguous.

### Q15. What is serialization's opt-in/schema model?

Automatic `Json` for every structural type can leak secrets, freezes internal fields as a
wire schema, and cannot express format-specific enum tags, flattening, validation,
versions or migrations.

Recommendation: opt-in derivation over format-neutral structural metadata/schema, with a
JSON codec as one consumer and explicit boundary DTOs/custom codecs. Unknown-field policy
and external names belong to each codec/schema, not one global `as` spelling.

### Q16. Is component-only interop technically sufficient? — current decision stands

ADR-0026 keeps Wasm components as the accepted boundary. ADR-0084 supplies the conservative
information-flow rule for opaque components. No evidence here satisfies ADR-0026's revisit
clause for a native escape.

Wasm components are an excellent safe default, but a foundational systems language may
need zero-copy native ABIs, kernels/devices, GPU APIs, SIMD libraries and platform calls.

Choose:

- components only, accepting that those workloads are out of scope; or
- a sharply marked native/unsafe capability boundary with explicit authority, effects,
  representation contracts and an IFC stop/conservative rule.

Adoption is irrelevant; technical reach and security theorem boundaries are not.

### Q17. Does Wizzy promise static information-flow control? — answered by ADR-0084

The language keeps a future per-value and program-counter flow analysis with robust
declassification and conservative opaque boundaries. It makes no theorem claim before
the normative chapter/Core rules land and ships no coexistence warning in the meantime.

If yes, design value labels, program-counter flow, public summaries, declassification,
opaque/foreign boundaries, mutable state and concurrency as an actual security type system.
Capture sets and object capabilities can support it but do not replace it.

If no, remove noninterference claims and keep precise authority/capability analysis. Do not
ship the known-false-positive coexistence warning as a substitute.

### Q18. Is `fip` a semantic API guarantee or optimizer evidence?

Frame-limited in-place reuse depends on call context, uniqueness, representation and
compiler analysis. A public promise that one backend knowingly ignores is not a promise.

Choose:

- every conforming backend checks/honors a precisely quantified allocation bound; or
- `fip` is inferred optimizer evidence shown by tooling/benchmarks, not source API or
  semver.

Recommendation: keep it inferred until the cost model and all supported backends can state
and test the same contract.

### Q19. What is the standard/prelude boundary?

The prelude is still not enumerated. A large standard library “promised forever” conflicts
with a lean trusted core and with evolving HTTP/regex/crypto/date standards.

Recommended layering:

- tiny stable prelude of language-defining types/protocols/functions;
- small trusted runtime/minting core for capabilities;
- curated but separately versioned standard packages;
- generated API inventory and examples/tests for every prelude name.

This decision gates placement and inventory for bootstrap functions, collection helpers,
iteration, `Heap`, codecs, the problem corpus, and ADR-0056's already-accepted named bitwise
API; it does not reopen whether those bitwise functions exist.

### Q20. What evidence admits a collection or algorithm to the prelude?

ADR-0068 originally mixed “the bound is impossible,” “users can implement the structure,”
and “the language should ship it.” The current evidence correction separates those claims;
the remaining catalogue should be graded with explicit criteria:

- asymptotic bound expressibility;
- ability to implement without privileged representation;
- frequency across compiler, server, systems, data and algorithm workloads;
- semantic error rate/boilerplate without a named abstraction;
- implementation/maintenance weight in the trusted prelude.

`Heap` is useful and may qualify, but its absence does not make Dijkstra impossible. Decide
standardization from the graded evidence, not the corrected false premise.

### Q21. What is the tagged-template protocol?

Do not revive a heterogeneous `List<Interpolation>` requiring dynamic top types. A modern
typed route is a builder/visitor elaboration: each literal segment calls `text`, and each
hole calls a generic `hole<T>(value, source, format)` while `T` is still statically known.
The compiler need not store unlike hole values in one collection.

Decide this after Q01. PEP 750 is useful evidence about preserving source text, values and
format specs, but Wizzy can retain stronger static typing through elaboration.

---

## 6. Decisions that survived the audit

Subject to the targeted corrections above, these foundations remain strong:

- Rust stage 0 and interpreter-before-optimized-backend sequencing.
- Required `let`/`var`, immutable-by-default bindings, and no mutable globals.
- Value-semantics surface with explicit `inout` and compile-checked exclusivity.
- Prefix `try`, `Result` for recoverable failure, and `Never` control-flow expressions.
- Structured, source-colorless concurrency; the effect and DRF claims need correction,
  not the absence of `async`/`await`.
- Ordinary interpolation, no String `+`, and one canonical formatter.
- Fixed-width integers, explicit numeric conversion, and stable overflow semantics once
  the recovery boundary is made honest.
- Newline termination and canonical leading-dot continuation.
- Structs/enums/protocol direction without inheritance.
- The canonical `for`, `while`, and `loop` forms and evidence-gated additional loop syntax.
- Lazy `??`, optional chaining, tuple assignment, and ranges as lazy ordinary values.
- Stable key sorting with one key computation per element, after its failure semantics and
  lawful order model are fixed.
- `T?` as the common optional spelling, with explicit documented ambiguity exceptions.
- `Set` and `Deque` as useful standard abstractions; their corrected evidence and Deque's
  amortized end-operation contract stand. Any Map/Set representation change first needs a
  stated contract and churn benchmark.
- Migration tooling and fixture extraction as principles. “Forever frozen” syntax and an
  impossible identical-spelling migration are not required by those principles.

---

## 7. Remaining implementation queue

Do not resume either the old numeric queue or the interrupted audit's Stage A blindly.
Split work by authority and root mechanism.

### Stage A — verified recovery checkpoint

The direct repairs listed in §2 were implemented and their full gate held. Stages B and C
below then held as separate representation and Float-law checkpoints, and the implemented
parts of Stage D followed. The live queue is Stage D's remaining items plus Stage E and the
readiness gates, in the dependency order maintained by the syntax-lock handoff.

### Stage B — safe-Rust `Value`/`Heap` representation held

`Heap<T>` now intercepts last-owner destruction and drains recursive children through an
explicit worklist. `WzList` represents a slice as shared storage plus offset and length;
observations use only that window, shared mutation detaches it, and resizing normalizes it.
The proof suite covers every recursive payload at 120,000 levels on a 512 KiB stack,
hidden-window equality/order/render/key laws, alias-safe replacement, and both evaluators'
slice mutation and nested writeback.

This closes the safe-Rust placeholder checkpoint, not ADR-0018's final engine. Destruction
is eager and may use O(n) auxiliary space; dead-object pointer reversal, deferred-free
budgeting, raw headers, precise RC insertion/elision, and reuse remain open. Cyclic graphs
also never enter a last-owner path. The Channel/Task cycles found in F05/F09 therefore
required a type/concurrency law rather than a collector workaround; ADR-0071's structural
`Data` boundary subsequently closed those language paths.

### Stage C — Float law checkpoint held

ADR-0069 records numeric finite order, explicitly supersedes the conflicting clauses,
and aligns scalar and aggregate comparisons, stable sort, `min`/`max`, both backends, and
the spec law. Direct finite-bit-class and every ordered aggregate-branch regressions close
the evidence gap without mixing this checkpoint with effects or syntax migration.

### Stage D — complete callable viability and restore the accepted implementation ledger

Callable-field/UFCS collision testing now uses reversible, input-local candidate probes,
including argument types, labels, defaults, bounds, closure escape, mutable-place
viability, recovery, and nested collisions (ADRs 0049 and 0070).

ADR-0079's general explicit type application and direct/stored call-interface boundary
are implemented and gated across syntax, formatting, checking, and both backends.

Foundation review did not repeal accepted records. Implement or explicitly supersede:

1. **Done:** ADR-0046/0072 parameter binder patterns and their call-label law.
2. **Done:** ADR-0050/0076 construction shorthand, bare-variant resolution, nullary value
   semantics, imported qualification, and collision rules.
3. **Done:** ADR-0052 mandatory import aliases with real migration diagnostics.
4. **Done:** ADR-0055/0075 exact naming checks and semantic cross-file/project rename.
5. **Done:** ADR-0056/0073 named fixed-width Int bitwise functions.
6. **Open:** ADR-0062 bootstrap functions, `proc` effect, and runtime simulators.
7. **Done:** ADR-0048/0077 `sort_by_key` and `Desc`.
8. **Done:** ADR-0068's graded problem catalogue using the corrected complexity
   categories.

Migrate affected versioned examples with each mechanism. Do not postpone all acceptance
corpus work until after a speculative v0.3 redesign.

### Stage E — governing-law reconciliation held; implementation remains

[The foundation law matrix](docs/research/foundation-law-matrix.md) now maps each accepted
feature to:

- governing/current ADR;
- superseded records;
- normative spec section;
- design rationale;
- implementation backend status;
- acceptance fixtures;
- evidence class for theoretical claims.

ADRs 0078–0085 resolve the effect/capture model, capability abstraction, structural
resources/unwind, deterministic/runtime-driver law, information flow, reserved-ledger
conflicts, and formal evidence classification. The matrix test prevents an accepted ADR
from disappearing. Its backend-status column is now the implementation queue; a law row
being indexed does not make an open feature complete.

### Stage F — readiness gates

- Migrate all 17 versioned examples through the actual migration path.
- Build a spec prose/fence consistency checker that catches claims as well as code blocks.
- Run a second independent model/auditor over the final corpus and law matrix.
- Delete the syntax-freeze slate and this handoff only when every item is closed or moved
  into a durable tracked record.

The AI-era-native plan is a separate queued research program. It does not preempt these
correctness and acceptance obligations.

---

## 8. Commit/checkpoint policy for the continuation

A reasonable sequence is:

1. `repair recovered invariants` — preserve the now-verified Range/String, callback, trait,
   callable-source, deep-key, percent, fixture, diagnostic, and documentation checkpoint;
2. **Held:** `repair Value/Heap representation` — stack-safe last-owner destruction for
   acyclic graphs and actual shared-window/COW List slices, with small-stack and
   both-backend evidence;
3. `make Float ordering lawful` — its own superseding ADR, code/spec/law tests, all gates;
4. `complete callable viability` — reversible type and mutable-place resolution;
5. one accepted syntax or migration mechanism per coherent checkpoint, with its affected
   versioned examples;
6. one evidence-backed foundational supersession per root mechanism;
7. final spec/corpus/readiness checkpoint after every backend and example agrees.

Never combine an unresolved semantic choice with a large mechanical migration. Never
commit generated or formatter churn before the governing law is stable. Before every
commit:

```powershell
cargo fmt --all
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
cargo test --doc
cargo test --release
cargo test --release --test differential a_long_soak_finds_nothing_either -- --ignored
git diff --check
git status --short
```

---

## 9. Compact continuation prompt

If context is lost, the next agent should be told:

> Resume Wizzy by inspecting the actual worktree and recent commits, then read `AGENTS.md`,
> this ledger, and `docs/research/foundation-law-matrix.md`. The matrix is the live indexed
> status; `docs/research/syntax-lock-handoff-2026-08-26.md` is retained as a historical
> checkpoint. Accepted ADRs remain law until evidence and an explicit supersession say
> otherwise. Preserve both-backend agreement, canonical fixtures, and the debug/release
> gates; do not replace a recorded missing foundation with a runtime fallback.
