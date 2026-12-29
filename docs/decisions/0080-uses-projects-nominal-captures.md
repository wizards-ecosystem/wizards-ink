# ADR-0080: `uses` Projects Nominal Capture Facts

- Status: accepted
- Amended by: [ADR-0182](0182-scope-deterministic-leaves-the-language.md) (deterministic scopes no longer read the facets; hover, inventory and query eligibility do)
- Amended by: [ADR-0248](0248-a-refused-call-keeps-its-arguments-in-the-callers-cleanup.md) (the caller owns its arguments until entry)
- Date: 2026-08-27
- Supersedes: [ADR-0037](0037-surface-forks.md) §1's ambient-only effect model,
  [ADR-0023](0023-theory-first.md) decision 2's claim that `uses` renders the entire
  capture set, and [ADR-0018](0018-research-pass-refinements.md)'s effect-exempt
  `debug.trace`
- Amends: [ADR-0008](0008-effects-dial-3.md),
  [ADR-0029](0029-marked-core.md), and
  [ADR-0034](0034-effect-versioning.md)
- Reaffirmed by: [ADR-0125](0125-wizzy-is-frontier-first-human-first-and-evidence-bound.md) (public `uses` is a compatibility ceiling and inferred exercise
  is reported separately, D12)

## Problem

The accepted documents define three incompatible effect systems.

- ADR-0023 makes an effect the set of capability **values** a function may capture.
- ADR-0037 makes `uses` ambient authority only and calls a channel operation pure because
  the handle was passed in.
- Wizzy Core models sets of capability **kinds**, while the compiler implements global
  textual labels plus higher-order parameter positions.

The disagreement is observable. Receiving from a channel can suspend and return changing
data; mutating future `Shared` state is not referentially pure; a handed filesystem
capability still lets a function read files; and an unresolved mark must not disappear
from a security summary. The current “bare signature is pure” sentence therefore means
different things in checking, query eligibility, manifests, and the formal core.

Text-global effect names have a separate authority defect. Two modules cannot both own a
local `cache` effect, and adding `fs.delete` can silently widen old `uses fs` source if a
namespace is treated as an open textual prefix. A public compatibility ceiling is also
not the same fact as what a body actually captures.

## Decision

**The compiler derives one full capture summary. `uses` is its canonical authority
projection, not a synonym for the whole summary.**

### Capture summary

A function summary contains ground capture origins, capture variables forwarded from
parameters, behavior facets, and an uncertainty bit.

- A **ground origin** is nominal: the declaration identity `(module, effect item)`, not
  its displayed text. It records whether authority was ambient, captured by the closure,
  or supplied through a parameter. Those provenances may display alike in `uses` and stay
  distinct in manifests and authority checks.
- A **capture variable** names the parameter whose callable or capability operations are
  forwarded. This is the existing higher-order “whatever `f` does” rule generalized to
  capability values.
- **Behavior facets** are `state`, `suspend`, `nondeterministic`, `terminate`, and
  `nonportable`. They are compiler facts, not effect declarations. A capture may carry
  more than one.
- **Unknown** is top for summaries. A mark or unresolved call sets it and propagates it.
  Local checking may continue through the mark; a security, authority, determinism, or
  compatibility query must report that its answer is incomplete and never silently
  under-approximate.

Calling through an explicit capability introduces that capability's nominal authority
kind regardless of whether the value was ambient, captured, or passed as a parameter.
Channel operations introduce `state` and `suspend`; a receive that can observe competing
senders also introduces `nondeterministic`. Process exit introduces `terminate`.
Allocation and mutation of an unshared ordinary value introduce no facet.

### Surface projection

`uses` lists the nominal authority kinds a call may exercise, including handed
capabilities. It omits behavior facets. Thus a bare signature means **no authority**, not
referential purity. `wzi effects`, hover, function-value types, determinism checks, and
query eligibility may show the other derived facts without asking an author to write
them.

A source function type's optional `uses` row constrains authority only. The checker keeps
the exact behavior facets while a concrete function value is flow-sensitive; storing it
behind a structural annotation that contains no facet syntax conservatively makes those
facets unknown. Deterministic/query-safe contexts reject that unknown rather than assuming
the value is non-suspending or deterministic. ADR-0078 deliberately provides no assertion
syntax that could lie about the fact.

The Dial-3 workflow remains: non-public source clauses equal the inferred authority
projection and carry exact fixes. A `pub` clause may be a compatibility ceiling. Every
API and manifest keeps these two fields separate:

- `inferred`: what the implementation can actually reach, with provenance and facets;
- `declared`: the public authority ceiling, when one was written.

Launch attenuation and manifests use `inferred`. Interface compatibility uses
`declared` when present and `inferred` otherwise. Neither flattens one into the other.

### Nominal effects and sealed namespaces

An `effect` declaration creates a nominal item owned by its module. Effect paths resolve
through ordinary module/import bindings; equal text in unrelated modules is not equal
authority. Dotted children are members of the owner's exported effect namespace.

Namespace membership is sealed by the module interface used to compile the program.
Canonical roll-up is allowed only over that exact member set. Adding a public member is an
authority/interface change: old binaries keep their old set, while source recompiled
against the new interface receives an effect-breaking diff before a rolled-up ceiling can
widen. A module cannot extend another module's namespace.

### Purity and query safety

Three derived predicates replace the overloaded word “pure”:

- **authority-free**: the `uses` projection is empty;
- **referentially deterministic**: no `state`, `nondeterministic`, `terminate`, or unknown
  capture can affect the result;
- **query-safe**: referentially deterministic, non-suspending, and portable, with inputs
  and captured values that have stable equality/hash semantics.

`query fn` checks the third predicate. Deterministic scopes check the facets they forbid.
Neither infers safety from an empty `uses` clause.

### Tracing

There is no effect-exempt guest `debug.trace`. The current language has no such intrinsic.
If guest tracing ships, it is an ordinary nominal `debug.trace` capability and authority
effect. Compiler diagnostics and host tracing outside guest semantics remain tool
operations, not Wizzy expressions.

## Rationale

One internal summary is smaller than parallel effect, capture, determinism, suspension,
and query analyses that rediscover the same edges. Projecting only authority keeps the
source clause stable and useful: callers care that a function can read files whether the
capability arrived ambiently or as a value, while they should not have to repeat a hidden
`suspend` color on every I/O call.

Provenance is retained because authority possession and behavior are different questions.
A package that accepts a read capability does not require ambient filesystem authority,
but its public API can still read; the summary can now state both facts. Nominal identities
and sealed namespace interfaces prevent unrelated packages and later children from
changing what old text authorizes.

The shipped implementation already supplies the useful spine: ground sets, forwarded
parameter positions, an explicit unsound flag in capability reports, and declared versus
inferred rows. This decision gives those facts one semantics instead of replacing working
Dial-3 behavior with a second checker.

## Revisit if

Behavior facets need to become public compatibility promises in real APIs. A superseding
record must name the caller that depends on the promise and define its source rendering,
subtyping, inference, and version rule. Silently calling every facet an effect or dropping
capture provenance are not compatible revisions.
