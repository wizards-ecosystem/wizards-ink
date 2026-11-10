# ADR-0040: `fip` Is Backend-Independent, and Compatibility Covers Every Public Clause

- Status: accepted; public flow compatibility includes inferred summaries under
  [ADR-0084](0084-information-flow-is-not-authority.md)
- Amended by: [ADR-0193](0193-interface-queries-carry-every-public-clause.md) (`fip` is inferred and displayed in
  M2)
- Date: 2026-08-24
- Extends: [ADR-0032](0032-shared-acyclic.md), [ADR-0034](0034-effect-versioning.md)

## Problem

[ADR-0032](0032-shared-acyclic.md) makes `fip` inferred, displayed and assertable "exactly
like a `uses` clause". Two differences the analogy hides were left undecided, and both
become expensive once `fip` ships.

**It was specified as backend-conditional.** ADR-0032 says enforcement is "observable only
on a compiled backend, so it is specified now and enforced on the bytecode VM and
Cranelift — never on the tree-walker, which cannot honor it." But v0.2's gate is a
differential test: every corpus program, every test block and every panic must produce
byte-identical output on both backends. An asserted `fip` that is checked on one and
ignored on the other is a program that passes under `--tree-walk` and fails without it,
which is precisely the divergence the gate exists to forbid.

**Compatibility covers only capture sets.** [ADR-0034](0034-effect-versioning.md) makes a
widened capture set on a `pub` item a major version and says nothing about the other
machine-maintained clauses. After [ADR-0038](0038-signature-disclosure.md), `fip` and flow
labels reach a public signature exactly when an author asserts them — which makes them
promises to callers with no stated compatibility rule.

## Decision

**1. `fip` is a compile-time property, checked identically on every backend.**

Whether a function allocates is decided by the compiler's analysis, not by the machine
that runs it. The check is therefore part of checking, and `wzi check` answers it with no
backend selected at all. What the tree-walker cannot do is *honor* `fip` — it will not
perform the in-place reuse the property describes — and that is a statement about
performance, not about whether the program is well-formed.

The distinction is the one already drawn for effects: `wzi check` proves a bare signature
performs no effect on every backend, and only the runtime differs in how fast it gets
there. ADR-0032's sentence is superseded on this point.

**2. Compatibility covers every clause a `pub` signature carries.**

ADR-0034's rule generalizes, because the reason generalizes — a public clause is a promise
to callers, and weakening a promise breaks them:

| Change to a `pub` item | Version consequence |
| --- | --- |
| Capture set widened | major (unchanged, [ADR-0034](0034-effect-versioning.md)) |
| Asserted `fip` removed | major |
| Flow label weakened — a `public` result becomes `secret`, or a `trusted` input becomes `untrusted` | major |
| Refinement weakened — a `requires` strengthened, or an `ensures` weakened | major |
| Any of them added or tightened | minor, or compatible |

`interface_diff` reports which clause moved and in which direction, so
`effect-breaking` becomes one case of `clause-breaking` rather than the only one the
tooling knows.

**3. A compiler upgrade that changes an inferred clause is not a package version event.**

`fip` and flow labels are inferred, and the analysis improves. Under
[ADR-0038](0038-signature-disclosure.md) an inferred clause is not written into source, so
an improvement changes what hover reports and nothing that was promised. Only an
**asserted** clause is public API, and an assertion cannot be silently invalidated by a
smarter compiler — it can only start being satisfied by more functions, never fewer.

The one case that remains is an analysis change that makes an *existing assertion* fail.
That is a toolchain regression and is treated as one: it breaks the build at the signature
that asserted it, with the diagnostic naming the analysis change, and it is a bug in the
toolchain release rather than a version event for the package.

## Rationale

The alternative to part 1 was dropping the assertion form and keeping `fip` hover-only,
which [ADR-0038](0038-signature-disclosure.md) already rejects in the general case: an
author who writes a clause is making a promise, and the language should hold them to it.
Making the check backend-independent costs nothing — the analysis runs at check time
regardless — and removes a whole class of "works on my backend."

Part 2 is the cheaper half of a rule ADR-0034 wrote for one clause and justified in terms
that never mentioned effects: "public effect rows become public API. That is the point."
Every public clause is public API by the same argument. Leaving three of them uncovered
would have meant discovering the gap when a library first asserted `fip` and then quietly
stopped.

Part 3 draws the line the version rule needs to stay honest. Without it, every toolchain
release that improved the reuse analysis would be a churn of major bumps across an
ecosystem for changes no author made.

## Consequences

- ADR-0032's backend-conditional sentence is superseded. `fip` joins the differential-test
  gate as a checking property both backends agree on.
- `interface_diff` and `diff_certificate` widen from effects to clauses; the queries change
  shape before either is built, which is why this is decided now.
- The tree-walker's status is stated rather than implied: it is the reference backend for
  *semantics*, and it does not implement the memory engine's optimizations. A `fip`
  function is correct there and slower.

## Revisit if

An analysis improvement invalidates asserted `fip` clauses often enough that part 3's
"toolchain regression" framing stops matching what people experience. That would be
evidence the property is too fragile to assert at all, and the answer is a superseding ADR
that removes the assertion form — not one that loosens the check.

**Amended 2026-11-09.** [ADR-0193](0193-interface-queries-carry-every-public-clause.md) makes `fip` an
inferred, displayed per-function clause, computed in checking before any backend is chosen, and shown by
`interface_diff` and `wzi effects`. The assertion spelling stays reserved, so no `pub` item can assert `fip`
in M2 and an inferred change never sets the compatibility verdict. The table and parts 1 to 3 stand.
