# ADR-0033: Information Flow on the Capture-Set Core

- Status: accepted in its fixed lattice and declassification direction; capture-set
  labels, the heuristic warning, and component claim superseded by
  [ADR-0084](0084-information-flow-is-not-authority.md)
- Amended by: [ADR-0187](0187-host-modes-are-launch-flags-and-an-audit-is-a-run-report.md) (`--deny <effect>` never existed)
- Date: 2026-08-24
- Extends: [ADR-0023](0023-theory-first.md) §2, [ADR-0009](0009-layered-authority.md)

## Problem

Effects answer *what can this function do*. Nothing answers *where can this data go*,
and the gap has a precise shape: a function that legitimately holds both `secrets` and
`net` — every sync tool, every backup client, every agent — is exactly where effect
tracking is blind. The compiler can say "it reads keys and it makes requests." It cannot
say whether the key went out over the wire.

That is the lethal trifecta — private data, untrusted input, an exfiltration channel —
now a catalogued breach class (OWASP Agentic Top 10, December 2025; the EchoLeak
zero-click exfiltration CVE). Google and Microsoft each rebuilt *dynamic* information
flow control outside their languages (CaMeL; FIDES, shipped experimentally in
Microsoft's Agent Framework) because no language offers it statically.

Twenty-five years of information-flow languages died — Jif, Flow Caml, Paragon — and the
verified cause is annotation burden, not unsound theory. That objection dissolves when
the annotator is a machine, which Dial-3 already is.

## Decision

**Data labels are capture-set labels. Wizzy commits to the full design now, ships the
lint immediately, and treats the noninterference theorem as a race rather than a track
item.** The theorem is **not yet `specified`**; the lint ships regardless, and is a lint
([ADR-0042](0042-theory-sequencing.md)).

**1. The label model — fixed, tiny, and inferred.**

- Two independent axes: `{public ⊑ secret}` for confidentiality and
  `{trusted ⊑ untrusted}` for integrity. **Separate modalities, not one lattice
  flipped** — that is the verified lesson from the Granule line, and collapsing them is
  the mistake that makes integrity claims meaningless.
- Labels are **declared only at the standard library's sources and sinks**:
  `secrets.read` produces `secret`, `net.receive` produces `untrusted`, `net.send` and
  `log.write` demand `public`. Everything in between is **inferred** and rendered in a
  machine-maintained clause beside `uses`, written by `wzi fix` like everything else.
- **No user-defined lattices in v0.x.** A type system with an open lattice is a type
  system users must design; a fixed 2×2 is one they only have to read.
- The control-flow half is already built: program-counter labels are formally effect
  lower bounds (POPL 2021), so `uses` carries it. Only per-value labels are new.

**2. Declassification is an ordinary capability.** `declassify` is a capability value —
mintable by the standard library, passable, attenuable, and deniable with
`--deny declassify`. Two rules come with it:

- **Robust declassification**: untrusted data may neither reach a declassifier nor steer
  one. That is the second theorem, and it is what stops an injected prompt from choosing
  what gets released.
- The Sabelfeld–Sands principles (semantic consistency, conservativity, non-occlusion,
  monotonicity) are spec-level acceptance tests, not prose.

**3. The lint ships now.** Any function whose capture set holds a secret source,
untrusted input, and an exfiltration sink is flagged — `lethal-trifecta`, naming all
three and where each entered. This needs nothing that does not exist: capture sets are
computed today. It is a warning, not an error, because the shape is sometimes correct
and the author is the one who knows.

**4. The theorem is scheduled work, not a someday item.** Termination-insensitive
noninterference over the capture-set core, mechanized in Lean — **not yet `specified`**
today, and gating no release ([ADR-0042](0042-theory-sequencing.md)). This is the one place
this ADR deliberately competes with shipping features, and the reason is that the slot
is closing: EPFL has the mechanized calculus and the agent benchmark, their CAIS 2026
best paper **explicitly concedes no formal proof of safety properties**, and they are
one paper from it. A 2026-08 search found no published work proving noninterference for a
capture calculus, and none proposing capture sets as flow labels with a theorem
([review](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/archive/review-2026-08-24.md) — a search, not a proof of absence). The race is worth
running on that reading; if the reading is wrong, the theorem is still the one this design
needs.

## The honest scope, stated up front

- **Termination-insensitive.** Timing and termination channels are excluded — the
  standard, verbatim-precedented scope. A program that leaks a secret by how long it
  takes is outside the claim.
- **Implicit flows stay coarse.** Fine-grained per-branch label raising mostly produces
  false positives in honest code, verified empirically. The data half is what matters in
  the adversarial regime.
- **Foreign code is labelled at its boundary.** A component
  ([ADR-0026](0026-interop-components.md)) receives labelled values across the canonical
  ABI, so a component handed `secret` data cannot export it to a `public` sink. What it
  does *inside* is unlabelled, so the guarantee is boundary-level: the component is a
  single node in the flow graph, not a transparent one.
- **The lint is a heuristic; the theorem is not.** They are separately named so nobody
  mistakes a clean lint for a proof.

## Consequences

- Manifests upgrade from *which capabilities* to *which data may cross which boundary*,
  which is the question the 2025-26 incident record actually asks.
- The standard library's source/sink labelling is a third thing the minting core is
  trusted for ([ADR-0028](0028-stdlib-scope.md)), and it is reviewed as such.
- A second machine-maintained clause joins `uses` and `fip`
  ([ADR-0032](0032-shared-acyclic.md)). Three inferred clauses is the point at which
  signature rendering needs a deliberate design rather than accretion.
- Label inference lands with the capability runtime in v0.3, because that is when
  sources and sinks become real values rather than ambient primitives.

## Revisit if

The inferred labels prove noisy in honest code in a way the coarse-implicit-flow rule
does not fix. That is evidence about the lattice's granularity, and the answer is a
superseding ADR — not a suppression flag.

**Amended 2026-11-09.** [ADR-0187](0187-host-modes-are-launch-flags-and-an-audit-is-a-run-report.md) records that `--deny <effect>` never existed and is not added. The launch has `--allow` and `--deny-all`, which select between refusal and one canonical grant, so "deniable with `--deny declassify`" above reads as "not covered by the grant".
