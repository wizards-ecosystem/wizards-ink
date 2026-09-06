# Alignment Audit, 2026-09-03: What the Field Did While Wizzy Was Being Built

Supersedes in part [alignment.md](archive/alignment.md) (2026-08-23). That audit stands except
where this one names a row. Sources verified 2026-09-03.

The 2026-08-23 audit scored ten decision clusters against practitioner surveys and the
2025-26 academic literature and found nothing contradicted. That still holds. What has
changed is not a decision but a landscape: the audit's single strongest claim was about
the *absence* of competition, and absence is the one thing a keyword pass cannot
establish. Ten days later the absence is gone.

## What is retracted

Two sentences, both about position rather than design.

**1. The AI-first compiler row is no longer "ahead of the field."** The scorecard gave it
`✅✅✅`, the only such mark in the table. The justification was that Hazel's typed holes
and type-constrained decoding "prescribe exactly our architecture" and that nobody was
building to the prescription. Somebody was, and then forty of them were.

[agentlanguages.dev](https://agentlanguages.dev/) is a community-edited catalogue of
languages designed for agents rather than humans to author. As of 2026-09-01 it tracks
**41 languages** across three camps: syntactic (strip ambiguity at the token level),
verification (make contracts mechanically checkable), and orchestration (constrain how
agents compose rather than what they write). Several sit directly on ground the audit
called empty:

| Project | Claim |
| --- | --- |
| Mog | host-granted capabilities |
| Boruna | capability-safe |
| Pel | capability control enforced at grammar level |
| AILANG | capability-based effects |
| Hale | compile-time effect certificates |
| Vera | LLM inference as a first-class typed effect |
| X07 | stable JSON diagnostics with quickfixes the toolchain applies deterministically |

MCP and LSP integration appear across many of the entries.

**2. "The differentiators practitioners are measurably asking for in 2026 are precisely
the two places Wizzy has no incumbent competition."** The two named were supply-chain
capability auditing and a compiler agents can trust. Both now have incumbents. The
sentence is withdrawn, not weakened.

The [claims matrix](../launch/claims.md) already forbids "first ever" and requires a fresh
literature and ecosystem search before any technical novelty claim. This is what that rule
exists to catch, and it caught it before a launch surface repeated it.

## What still stands, and why it is not a smaller claim

The catalogue's inclusion bar is that a project is designed **for LLMs and agents to
author code**. That is the opposite of Wizzy's stated design center.
[ADR-0023](../decisions/0023-theory-first.md) records the position the 2026-08-23 audit
itself provoked: Wizzy is theory-first and adoption-agnostic, built for human engineers,
AI-using or not, with source that is readable by both. The AI-first compiler is an
amplifier for a language that is already worth writing, not the reason it exists.

So the correct reading is not "Wizzy has competition it did not know about." It is that a
field formed around a *different* problem, and its existence makes the old sentence false
without making the design wrong. Three things separate the work, and none of them is a
novelty claim:

- **The audience.** Every catalogued project optimizes for a non-human author. Wizzy's
  surface answers to a reader first, which is what the acceptance corpus tests.
- **Where authority comes from.** Capability-safe *execution* is what several of them
  offer. Wizzy derives its capability manifest from inferred effects and nominal capture
  summaries, so the manifest is a consequence of the program rather than a declaration
  beside it. Whether any catalogued project does the same is unknown and would need
  reading each one, which this pass did not do.
- **Maturity, in the honest direction.** Most of the catalogue is early. So is Wizzy.
  Nothing here supports a comparison in either direction, and the
  [claims matrix](../launch/claims.md) forbids one.

## Consequences for the record

- The scorecard's `✅✅✅` becomes `✅✅`, on the same evidence as the other strongly
  aligned rows: the architecture is right for the problem, and the problem now has other
  people working on it.
- Risk #1 in the original audit, the admiration-adoption chasm amplified by AI's
  incumbent bias, is unchanged and if anything sharpened. Forty other languages absent
  from training data are forty other projects discovering that the queryable compiler has
  to carry the weight.
- The rechecking obligation is the real lesson. An absence claim decays. The
  [launch outlets](../launch/outlets.md) record already carries a 30-day recheck rule for
  external facts; the same rule belongs on any claim of the form "nobody else is doing
  this," and this document is the first application of it.

## Two theorem rows overstate their prior art

Separate from positioning, [ROADMAP.md](../../ROADMAP.md)'s theorem table carries six
open-problem claims from the same 2026-08-23/24 research pass. The table already says the
right thing about provenance, that each row means *no treatment was found* rather than
*none exists*. Two rows now have treatment found, so the rows move.

**Incremental ≡ batch.** The row read "no language has proved this about a production
incremental checker." From-scratch consistency, the property that incremental evaluation
always produces the same answer as re-running, is proved for Nominal Adapton's core
calculus ([Incremental Computation with Names](https://arxiv.org/abs/1503.07792), OOPSLA
2015), which also establishes that misuse of names costs performance but never
correctness. The theorem class is settled. What is open for Wizzy is narrower and should
be stated as such: the same property for a *marked* calculus, where the incremental result
must agree with the batch result about the marks too.

**Totality of marking, applied to effects.** The row read "the recipe is mechanized
(Hazel, POPL 2024); nobody has applied it to *effects*." The gradual machinery the marked
calculus is built on, an unknown element plus consistency, was applied to effects a decade
earlier: [A Theory of Gradual Effect Systems](https://dl.acm.org/doi/10.1145/2628136.2628149)
(ICFP 2014), extended as Gradual Type-and-Effect Systems (JFP 26, 2016), by Bañados
Schwerter, Garcia and Tanter. What that work does not provide is *totality*: a procedure
that marks every parse tree, so that no program is meaningless. Gradual consistency and
total marking are different properties, and only the second is open.

**Acyclicity** was flagged for re-scoping and does not need it in the direction expected.
The gap a previous audit found, identity-owned payloads able to close a cycle through a
channel or a task result, was closed by
[ADR-0071](../decisions/0071-identity-payloads-require-data.md). What the row should not
say is "the safe fragment" without naming it, since the guarantee rests on `Data` holding
transitively at every identity-owned payload rather than on the whole language.

## What this audit did not do

It read the catalogue's summaries, not the 41 projects. Any statement about what a
specific project does beyond its own one-line claim would need that reading, and none is
made here. A comparison of maturity, quality, or approach against any named project is
outside what this evidence supports.
