# ADR-0034: Effect-Aware Versioning and Diff Certificates

- Status: accepted; declared ceilings and inferred captures kept distinct by
  [ADR-0080](0080-uses-projects-nominal-captures.md)
- Amended by: [ADR-0193](0193-interface-queries-carry-every-public-clause.md) (the four queries, one
  verdict type, and the publish-time refusal are specified there),
  [ADR-0250](0250-effect-aware-install-locks-narrow-the-prior-art-claim.md) (later effect-lock prior art)
- Date: 2026-08-24
- Extends: [ADR-0008](0008-effects-dial-3.md), [ADR-0009](0009-layered-authority.md)

## Problem

A dependency goes from 1.2.3 to 1.2.4. What changed? Today the answer is: trust the
version number. Semantic versioning only ever promised something about API *shape*, and
the empirical record says even that is unreliable — roughly a third of Maven minor and
patch releases break clients, and 28.6% of Go non-major upgrades do.

Manifests are already derived per package ([design/authority.md](../design/authority.md)),
which means Wizzy can answer a question no other ecosystem can: *a patch release that
gains network access cannot be labelled a patch release.* Nothing decided that it should.

A 2026-08 search found neither of two things ([review](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/archive/review-2026-08-24.md) — a
search, not a proof of absence): published effect-aware or capability-aware semantic
versioning — "a minor bump that silently gains network access is a breaking change"
turned up in no paper and no tool — and any proof-carrying diff line. The rule below is
worth having either way; only the first-mover claim depends on the search.

## Decision

**A widened capture set on a public item is a major version, and the compiler says so
mechanically. A diff carries a certificate of what it can do.**

**1. The versioning rule.**

- Widening the capture set of any `pub` item is **major**. Narrowing is compatible.
  Adding a `pub` item is minor. Changing a `pub` signature's shape follows ordinary
  semver.
- The registry enforces it, Elm-style: a mislabelled bump is refused at publish, not
  discovered at install.
- The queries: `public_interface(package)` returns signatures plus effect rows;
  `interface_diff(v1, v2)` returns `additive | breaking | effect-breaking`.

**2. A `pub` clause is a promise, not a measurement.** This is the rule that makes part 1
usable rather than brutal. Adding one logging call to a public function widens its clause
and would otherwise force a major version — honest, and unlivable.

- A **`pub` item may declare a wider `uses` clause than it currently needs.** That
  declaration is its promise to callers about what it may *ever* do, and reserving
  headroom is how a library author avoids a major bump for tomorrow's log line.
- `dead-effect` becomes a **warning** on `pub` items and stays an **error** on private
  ones, where there is no compatibility to protect and an unused clause is simply wrong.
- `wzi fix` still writes the tight clause. Widening is always the author's deliberate
  act, and `wzi effects` shows declared and inferred side by side so the headroom is
  visible rather than mistaken for a fact.

**3. Diff certificates.** `diff_certificate(base, patch)` returns the effect bound of the
change and the interface delta:

> *this diff cannot perform effects outside `{fs.read}`, and no public signature changed*

That is the review question agent-written code actually raises, it is decidable from
capture sets today, and it is honestly scoped: a **bound**, never a proof of
correctness. It is consumed by CI, by review UIs, and by the registry.

**4. `def_hash` is a derived query.** Every elaborated definition has a content hash,
exposed through the query API for caching, provenance and agent-fleet memoization —
the same definition gives the same hash anywhere, so a fleet of agents can share results
without sharing a machine.

It is **deliberately not the identity or storage model**. Unison 1.0 verified the
adoption wall: abandoning git-native tooling is the cost, and the ecosystem stayed
small. Wizzy keeps git and takes the query. No published analysis of content-addressed
code *for AI agents* exists, which makes the accompanying essay a free first.

## Why this is the cheapest thing in the document

No new theory. Capture sets are computed, manifests are derived, the query table exists,
and the CLI already speaks JSON and SARIF. What is missing is weeks of tooling and one
rule — and the rule has to be fixed **before a registry exists to ossify it**, which is
why it is decided now rather than with the package manager.

## Consequences

- Public effect rows become public API. That is the point, and part 2 is what keeps it
  from being a trap.
- `dead-effect` gaining a `pub`/private split is the first diagnostic whose severity
  depends on visibility. The justification is that visibility is exactly what
  compatibility means.
- The registry is now specified enough to build: it needs `public_interface`,
  `interface_diff`, and a publish-time check. It is not yet designed —
  [ADR-0026](0026-interop-components.md)'s ecosystem question is where packages
  come from at all.
- None of this covers pure-behavioural breakage. A patch that computes the wrong answer
  in the same effect set passes every check here, and the certificates say so.

## Revisit if

Headroom clauses become the norm rather than the exception — every `pub` function
declaring `uses io, fs, net` to avoid ever bumping major. That would make the rule
worthless and is evidence that the version consequence is mispriced, not that the clause
should be tightened.

**Amended 2026-11-09.** [ADR-0193](0193-interface-queries-carry-every-public-clause.md) specifies the
queries this record decided. `interface_diff` returns `additive | compatible | clause-breaking{effect|fip} |
breaking` in place of `additive | breaking | effect-breaking`, and `wzi authority-transition` uses the same
verdict type. `wzi publish` runs the diff and refuses a mislabelled bump. `def_hash` carries
`scheme = "fmt-1"`. The versioning rule, the promise-not-measurement rule and the certificate sentence stand.

**Amended 2026-12-28 by [ADR-0250](0250-effect-aware-install-locks-narrow-the-prior-art-claim.md).**
The August search describes what that search found then. Flix's later 2026 effect-aware
package manager uses effect lock files at install, so the absence claim is no longer
current. The publish-time semantic-version rule and certificate here remain distinct.
