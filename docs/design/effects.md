# Effects and capture summaries

An effect is a kind of authority a function may exercise, such as `io` or `fs.read`.
Functions that exercise authority show their effects in a `uses` clause the compiler
infers and checks.

A function that exercises no authority has no clause: a bare signature is the promise that
it exercises none, not an omission ([spec/13](../spec/13-effects.md)).

"Dial 3" names that setting on a dial of how visible effects could be: invisible and
fully inferred, declared only at public boundaries, or always visible and maintained by
the machine. Wizzy chose the third, and `wzi fix` writes the clauses. This page gives the
rationale; the normative rules are in the specification.

Decision: [ADR-0008](../decisions/0008-effects-dial-3.md), amended by
[ADR-0018](../decisions/0018-research-pass-refinements.md) after the adversarial
research pass ([research/effects.md](../research/effects.md)), and reconciled by
[ADR-0080](../decisions/0080-uses-projects-nominal-captures.md). Clause merging follows
[ADR-0103](../decisions/0103-uses-merge-is-base-aware.md).

[Specification chapter 13](../spec/13-effects.md) owns the normative rules. This page
explains visible clauses, hidden suspension facts, and capability-based mocking.
The specification wins if the two disagree.

**Status: enforced.** Set-based rank-1 inference over the call graph, both-directions
clause checking, machine-applicable fixes behind `wzi fix`, sorted-and-rolled-up
canonical rendering in `wzi fmt`, and `wzi effects` over the same analysis. Nominal
module identity, visibility, provenance, forwarding/cleanup positions, behavior facets,
and unknown/top share one capture-summary spine, and stored and returned function types
carry effect rows (§Function types). The later piece is capability-value mocking
(§Effects power determinism).

## The model

An **effect** in source is a nominal authority kind running a function may exercise:
`io`, `fs.read`, `fs.write`, `net`, `proc`, `time`, `random`, and `ambient`
([authority.md](authority.md)). Authority is transitive: a function has the union of its
own exercised kinds and those of everything it calls, including kinds reached through a
handed capability. `random` is the replayable generator; the secure source is `std.secrets`
under the sibling effect `secrets`, decided by
[ADR-0139](../decisions/0139-secrets-are-minted-under-their-own-effect.md) and landing at
M2, so a manifest tells a replayable draw from a minted secret.

The compiler's full capture summary is larger. It retains nominal origin/provenance,
higher-order capture variables, unknown/top, and `state`, `suspend`, `nondeterministic`,
`terminate`, and `nonportable` behavior facets. `uses` is the authority projection of
that summary; it is not another name for the whole summary.

### Projections of the summary

One summary, several projections, and a consumer reads the one its question needs:

| Facts kept apart in the summary | Who reads that projection |
| --- | --- |
| Nominal authority kinds, the `ground` set | `uses` checking, launch preflight and the root grant, the manifest's category half, package diffs |
| Capture provenance: ambient, captured, supplied, per effect | Capability reports, escape checking, the attenuation scopes M2 adds, diagnostics that say where authority came from |
| Forwarded callback positions and cleanup positions | Implicit polymorphism at call sites, cleanup obligations that travel with a value |
| Behavior facets: `state`, `suspend`, `nondeterministic`, `terminate`, `nonportable`, five independent axes | `scope deterministic`, query eligibility, native eligibility, portability, hover |
| Unknown/top | Every strict consumer, which reports an incomplete answer rather than under-approximating |
| Declared public ceiling beside inferred exercise (G-053) | Interface compatibility, audit mode, package diffs, `wzi effects` |

Three rules keep the projections honest as the model grows. Equality of one projection
never implies equality of the summary: two functions with the same `uses` clause may
differ in provenance, cleanup positions or facets, and the summary's own equality compares
every component. Unknown never becomes authority-free or pure: erasing a concrete callable
behind a structural annotation makes its facets unknown, never absent. A declared ceiling
bounds inferred exercise and never replaces it. A call through an interface bound reaches
whichever implementation the caller's type argument selects, so its summary is the
requirement's declared ceiling, with `supplied` provenance, and every behavior facet; the
implementation's own inferred exercise is held under that ceiling where its conformance
is declared ([ADR-0133](../decisions/0133-an-interface-is-conformed-to-explicitly.md),
[chapter 10](../spec/10-traits.md#interfaces)). The facets are independent axes, not a
tree: a tree-shaped classifier of the kind the capability-classification literature
studies (`cited` in the [reset record](../research/documentation-reset-2026-09-06.md#research-recheck))
is a candidate vocabulary for ceilings and grants over the nominal effect forest, and
would be wrong for facets, where one value is at once, say, suspending and portable.
What a summary must survive as a value crosses storage, an edit, an optimization pass
and a task boundary is stated per boundary in
[compiler-architecture.md](compiler-architecture.md#pass-contracts) and per row in
[interactions.md](interactions.md).

Suspension is never displayed in `uses`: under green threads nearly every I/O operation
implies it, so displaying it would double diff churn and re-introduce function coloring.
It is tracked in the full summary and exposed separately in callable queries and
runtime observations. ADR-0078 resolves the old `@nosuspend` conflict: a context that
requires non-suspension must consume the inferred predicate, never a source annotation.
That accepted contract does not establish a currently implemented source-level
non-suspension consumer. Fuel scheduling and synchronous host duration remain separate
from the possible-suspension fact.

Wizzy's rule:

1. **Every authority-exercising function's signature shows its true authority
   projection** in a `uses` clause. A bare signature proves authority freedom, not
   referential determinism.
2. **Humans never maintain the clauses.** The compiler derives the conservative authority set;
   `wzi fix` and IDE integration insert and update `uses` clauses automatically. A
   missing or stale clause is a compile error whose fix is one keystroke.
3. The clause is a **contract**: having effects outside it is an error. A non-public
   clause is also checked in the other direction, so it equals the current inferred
   authority exactly. A public clause is a canonical compatibility ceiling and may
   reserve authority that the current body does not yet reach.

```wzi
fn score(user: User) -> Int { ... }              // bare = authority-free

fn save(r: Report) -> Result<(), fs.Error>
    uses fs.write
{ ... }

fn main() uses io, fs.write, net { ... }          // complete authority projection
```

Why this beats the alternatives: with fully inferred, invisible effects, a dependency
update can silently start exfiltrating data (the type system knew; no human saw), and
declaring effects only at public boundaries hides effect creep inside modules. Dial 3
costs a little signature length, and the compiler pays the bookkeeping.

Compiler authority results name the current body's exercise `inferred` and keep its
written ceiling in `declared`, which is null when no clause is written. An `unknown`
result leaves inference incomplete; an empty inferred set then does not establish
authority freedom. `reserved` names declared headroom. `wzi effects` and generated
documentation show inference and the ceiling separately. These result fields are
implemented; package-update compatibility and audit enforcement remain later work.

The implemented [authority-transition query](tooling.md#comparing-authority-before-an-edit)
compares a function before and after a candidate edit without publishing that edit.
It distinguishes changed exercise from a changed effective bound and keeps forwarding,
generic cleanup, nonescaping callable parameters, behavior and capture provenance as
separate changes. Nominal effect owners and namespace members determine the comparison;
equal printed clauses alone do not establish equal authority. Incomplete inference
retains known facts without certifying a decrease or compatibility.

Hover, scope symbols, member candidates and typed-hole fits carry the same compiler-owned
`callable` facts. A checked call describes its selected function, including the selected
overload. An overload group without a selected target, a stored function value, or an
interface requirement keeps `unknown: true`; its empty inferred set does not establish
authority freedom. Noncallable values have no callable payload. Builtins report their
authority and behavior metadata through the same projection.

Symbols and fits separately name candidate admission authority `required`. This keeps
the ceiling used to admit a candidate distinct from its current body's exercise: unused
public `io` headroom still excludes the function from an authority-free typed hole.
Growing or decreasing inference within that ceiling changes callable facts without
changing admission. LSP hover and completion display these facts and uncertainty beside
the signature. Inferred suspension describes parking, where pending cancellation is
also delivered. Fuel checks at call entries and loop back-edges can yield or deliver
cancellation without it, and the absence of `suspend` does not bound synchronous
host-callback duration.

## Effect namespacing and extensibility

- Nominal declarations display as a dotted hierarchy: `fs.read` and `fs.write` roll up to
  `fs`; `uses fs` grants the sealed member set of the compiled module interface.
- **The compiler has no built-in effect list.** Effects are *declared* where their
  primitives live: `std.fs` declares `fs.*`, `std.net` declares `net`. A third-party AI
  library declares `effect ai` and its `ask` primitives carry `uses ai`, and the language
  never hard-codes `ai` (or anything else). New domains extend the system without
  compiler changes.
- **An effect belongs nominally to the module that declared it.** Equal text in unrelated
  modules is not equal authority. It may be declared once; `pub effect` exports the name,
  and a private one is only nameable where it was written. A local `effect io.extra`
  creates a local nominal tree and cannot extend or impersonate standard `io`. Adding a
  public child is an interface/authority change and never silently widens an old compiled
  row. For the same reason, **only an effect namespace rolls up** within one owner: `fs`
  is a standard namespace, so its `fs.read` + `fs.write` renders as `fs`; an unrelated
  local `io.extra` never rolls up with standard `io`.
- **One effect set has one spelling.** A clause is checked against the canonical
  rendering as written, so `uses fs.read, fs.write` is corrected to `uses fs`, which is
  what lets `wzi fmt` (which sorts) and `wzi fix` (which rolls up) agree without the
  formatter knowing the effect forest.
- Higher-order functions are effect-polymorphic implicitly: `map(f)` has whatever effects
  `f` has. The programmer writes nothing; the machinery (set-based effect inference,
  sound and decidable at rank 1, per Koka/Flix) lives in the compiler. Explicit
  effect-polymorphism syntax is deliberately absent.

## Function types: where effect syntax does appear

The research pass confirmed what every effect-typed language discovered: the "never
write effect syntax" promise must draw its honest boundary at **functions stored in
data**. The rule (Flix's, proven livable):

- A bare `fn(A) -> B` type in **parameter position** is implicitly capture-polymorphic:
  callbacks and HOFs never need annotation, and a bare-looking `map` signature is
  *polymorphic*, not authority-free. Documented loudly.
- A bare `fn(A) -> B` in a **struct field or return position** means **authority-free**.
  Storing or returning an authority-using function writes the authority row into the type:
  `on_click: fn() -> Unit uses net` (parenthesised when there is more than one:
  `uses (net, fs.write)`, so its comma cannot be read as a parameter separator).
  This is the only place effect syntax is hand-adjacent. `wzi fix` does not write rows
  yet; the diagnostic names the row to write.
  Rows are ordered by inclusion, covariantly in a result and contravariantly in a
  parameter, and the order is applied where a function value flows, never inside other
  type constructors. Behavior facets remain exact for a concrete value and become unknown,
  recorded as every facet, when a structural annotation erases them.
- Interface requirements may carry `uses` ceilings that every conformance must fit
  ([ADR-0133](../decisions/0133-an-interface-is-conformed-to-explicitly.md)): an
  implementation is held under its requirement's ceiling where its conformance is declared
  (`ceiling-exceeded`), and a call through a bound carries the ceiling
  ([chapter 10](../spec/10-traits.md#calling-through-a-bound)).

The two rules answer two different questions, and both stay. A parameter callback is
polymorphic because its supplier is the call site, where the concrete summary is known
and flows through the forwarded position. A stored or returned bare `fn` is a promise
about a value whose supplier the consumer may never see, so authority-free is the only
default that cannot lie, and a row is how a wider promise is written.

The mechanism is bounded and rank-1. Inference copies a function value's type where it
flows into a typed position, with a fresh row variable in place of each of its rows, and
records the position's row for the value; the effect checker then holds the value's own
summary to that row, or, where no annotation fixed it, adds the summary to the row
variable, which a later call through the position reads. A call through a value whose
type has a row exercises the row with `supplied` provenance and every behavior facet.
Rows written in signatures, fields and type arguments are concrete, so a generic
container carries its row in the type argument and generic code never names authority.
Two facts stay distinct that a row alone would blur: the authority an invocation may
exercise, which the row bounds, and the authority a callable holds by capture, which the
function storing, returning or passing it records with `retained` provenance and which
does not disappear when the value is stored, aliased, returned, or passed across a module
boundary. Unknown summaries fit no row. The acceptance is paired programs: the same
operation stays rejected through two layers of generic storage, an alias, a returned
closure and a module boundary, and the safe version passes through the same layers
without spreading unrelated authority into any signature
([G-047](../../ROADMAP.md#m1-foundation-repair-and-the-final-pre-baseline-surface)), as
`tested` by the paired programs in `crates/wizc/tests/effects.rs`.

## Machine-maintenance hygiene

The failure modes of generated annotations (F# signature files' drift, diff noise,
review blindness) are designed against, not hoped away:

- Canonical formatting: sorted effects, deterministic layout, `uses fs` rollup when all
  sub-effects are present, so the formatter and fixer can never disagree.
- A **semantic merge driver for `uses` lines** ships with the toolchain from day one. It
  performs a base-aware set merge, so removals survive and divergent public headroom is
  never invented ([ADR-0103](../decisions/0103-uses-merge-is-base-aware.md)).
- CI distinguishes **effect added** (requires human acknowledgment, reviewed like a
  lockfile change) from **effect removed** (auto-cleaned silently). Annotation blindness
  is prevented by making only the dangerous direction demand attention.
- There is no effect-exempt guest trace intrinsic. A future guest `debug.trace` is an
  ordinary nominal capability/effect; compiler-host tracing is outside guest semantics.

## Panics are not effects

Panics (bugs, overflow, bad indexing) are untracked aborts; a `panics` effect would end
up on nearly every function and prove nothing. Recoverable failure is already visible as
`Result`. See [spec/07-errors.md](../spec/07-errors.md).

## Effects power determinism and testing, via capability values rather than handlers

Because `time`, `random`, and `net` are effects backed by opaque capability values, `wzi test`
swaps implementations: fake clock, seeded randomness, recorded network,
`with time = FakeClock(start: 0) { body }`. These are **tail-resumptive capability
values** (a fake clock is just a record of functions), *not* delimited-continuation
effect handlers: multi-shot continuations are permanently out of the language because they
duplicate stack references, which is poison for the non-atomic refcounting memory model
([research/effects.md](../research/effects.md)), and mocking never needs them.
Generators, if ever wanted, arrive as green-thread coroutines instead. (**Not yet
implemented**: it needs the capability values of v0.3.)

## The core semantics: `uses` projects capture facts

Committed by ADR-0023 and completed by ADR-0080: internally, a function carries nominal
capture origins, forwarded capture variables, behavior facets, and uncertainty. The
`uses` clause is its authority projection; nothing about the Dial-3 editing experience
changes. System Capless motivates tracking captures hidden by generic abstractions;
modal effect types offer a separate account of effects and capabilities. These are
specific precedents, not a consensus or a proof of Wizzy's implementation. The
[dated research comparison](../research/frontier-alignment-2026-10-11.md) separates their
assumptions from Wizzy's invocation, cleanup and ownership obligations. What this buys:

- Effects and capabilities ([authority.md](authority.md)) are **one theory at the
  core**, not two coordinated layers, so `uses fs.read` means "may use an `fs.read`-class
  capability," and the future authority-soundness theorem ([formal.md](formal.md)) is stated once.
- Derived manifests expose compiler-derived captures and uncertainty. A soundness
  argument still needs to connect those summaries to actual invocation and cleanup;
  the cited capture calculi do not supply that argument for Wizzy.
- A future change to the internal effect representation must preserve the accepted
  authority projection and source contracts. A modal representation would require its
  own implementation and preservation evidence.

## Static authority is not a runtime grant

An effect item names an authority kind and a capture summary says what code can exercise.
Neither mints the capability value that lets an operation run. Runtime possession and
launch attenuation control what code may do: [authority.md](authority.md). The
`wzi capabilities` manifest is derived from capture summaries, never hand-written.
