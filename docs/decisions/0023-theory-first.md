# ADR-0023: Theory-First Stance and the Upgrades It Commits

- Status: accepted (amends ADR-0008/0009's internal semantics; extends the roadmap);
  decision 2's direct `uses` rendering superseded by
  [ADR-0080](0080-uses-projects-nominal-captures.md), and decision 3's sequencing
  superseded by [ADR-0042](0042-theory-sequencing.md)
- Date: 2026-08-23
- Superseded in part by: [ADR-0125](0125-wizzy-is-frontier-first-human-first-and-evidence-bound.md) (decision 1's success criteria and the market-share
  framing; decisions 2, 4, and 5 stand)

## Problem
The 2026 alignment audit ([research/alignment.md](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/archive/alignment.md)) framed
incumbent-following adoption risk as existential and left the strongest academic
directions as "watch items." The language owner rejected that framing: **Wizzy is a
state-of-the-art, theoretically grounded language built on current academic research,
serving human engineers — including those who use no AI — with code that is human- and
AI-readable. Market share against incumbents is not the success metric.**

## Decisions

**1. Success criteria (vision-level).** Wizzy succeeds if: (a) its core is formally
specified and its central guarantees mechanically proven; (b) programs are maximally
readable to humans first, AI second; (c) every tool works fully for an engineer who
never touches AI — the AI interfaces are *clients* of the compiler, never dependencies;
(d) the design keeps building on the research frontier. Adoption is welcome, never
steering.

> Decision 1 is superseded by [ADR-0125](0125-wizzy-is-frontier-first-human-first-and-evidence-bound.md).
> The replacement is the thesis in [docs/vision.md](../vision.md): Wizzy is frontier-first,
> human-first, and evidence-bound. Readability is a constraint on how technical leverage is
> delivered, not the reason to choose the language; a guarantee counts only in the class its
> retained evidence earns, so a theorem is a success criterion once it is `mechanized`, not
> before; (c) survives as constitution item 13 and the human-first rule, and (d) as item 1.

**2. Effects get a capture-set core, now — not as a watch item.** The internal semantics
of the effect system is committed to the direction the 2025-26 literature converged on
(Scala Capless OOPSLA 2025; Rows-and-Capabilities-as-Modal-Effects 2025): **a function's
effect is the set of capability values its body may use** (its capture set). ADR-0080
retains that core and supersedes the sentence that made `uses` its entire rendering:
`uses` is the authority projection, while behavior facets and provenance remain derived
facts. The machine-maintained Dial-3 experience is unchanged. Consequences: effects and capabilities (ADR-0009) become one theory at the
core rather than two coordinated layers; derived manifests gain a path to
*soundness-backed* scopes (capture tracking) instead of best-effort forever; and if
modal effect types mature, retargeting is a core swap, not a redesign.

**3. A formal theory track joins the roadmap** ([design/formal.md](../design/formal.md)):
a small typed core calculus ("Wizzy Core") written alongside the v0.1 interpreter;
mechanized (in Lean 4) type-and-effect soundness with v0.2; a **machine-checked
data-race-freedom theorem** for inout + COW values + green threads *before* structured
concurrency ships (meeting the bar set by DRF-à-la-Mode POPL 2025 and Verona PLDI 2025);
and a published analysis of fuel-based preemption — currently engineering folklore with
zero academic treatment, i.e. a contribution Wizzy can make, not just consume.

> The *sequencing* here is superseded by [ADR-0042](0042-theory-sequencing.md): the gate
> is the calculus and it gates v0.3, no theorem gates a release, and every guarantee names
> its evidence class where it is claimed. The theorems above are unchanged and still
> wanted; as of 2026-08-24 every one of them is **not yet `specified`**, because the
> calculus they would be statements about is not written. The gate this ADR set was not
> merely missed — it asked for a proof about an artifact that does not exist, and could
> not have been met in the order written.

**4. The memory analysis is framed as inferred modes.** The compiler's internal
uniqueness/borrow/locality analysis (ADR-0010/0018) is specified in the vocabulary of
mode systems (OxCaml ICFP 2024; Lorenzen's work bridges Perceus and modes), so
mode-system results transfer directly and a Perceus+modes hybrid remains a core-level
evolution, not a rewrite.

**5. Generation-time compiler queries move from "planned" to committed** (prefix-
typability, type-inhabitation — PLDI 2025's prescription), sequenced with the v0.2
query API. They serve constrained decoding *and* non-AI clients (structure editors,
refactoring tools) equally — one API, two audiences.

> **Status, 2026-09-06.** Type inhabitation shipped as `holes`, `fits`, and
> `contextFor`, with `expectedType` answering between tokens
> ([ADR-0029](0029-marked-core.md)). Prefix-typability had not been built; the owner
> decided to build it in M1 as row G-031 of the
> [program map](../../ROADMAP.md#m1-foundation-repair-and-the-final-pre-baseline-surface).

## Rationale
Directed by the language owner. Every upgrade here was already identified by the
research as the frontier; this ADR converts hedges into commitments and writes down the
value system that future trade-offs answer to.

## Revisit if
The stance is foundational; individual technical pieces revisit per their own ADRs. If
mechanization effort measurably starves implementation progress, the theory track's
*sequencing* (not its existence) gets rebalanced.
