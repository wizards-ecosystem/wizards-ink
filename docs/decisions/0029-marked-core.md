# ADR-0029: Wizzy Core Is a Marked Calculus

- Status: accepted; mark summaries amended by
  [ADR-0080](0080-uses-projects-nominal-captures.md) to retain unknown capture provenance
- Date: 2026-08-24
- Extends: [ADR-0023](0023-theory-first.md) §3

## Problem

Three of Wizzy's four success criteria ([ADR-0023](0023-theory-first.md) §1) rest on the
compiler being *askable*: tools work fully, AI interfaces are clients of the compiler,
and the central guarantees are proven. A program being written is broken most of the
time — while a person types, and while an agent generates. If the answer to a query is
"analysis unavailable" exactly then, the thesis is hollow.

The behaviour already exists and is not committed to. The parser is resilient, so every
text is a tree. A type the checker cannot work out becomes `{error}` rather than
stopping it. A `???` has the type that belongs there and never cascades. All of that is
deliberate engineering, and none of it is a rule: nothing obliges the next feature to
preserve it, and nothing can be claimed about it.

## Decision

**Wizzy Core is a marked calculus. Every parse tree elaborates to a well-typed core
term; errors are *marks* carried in the tree, never a reason to stop.**

Four parts, and the first is the one with teeth:

**1. The rule.** Marking succeeds on every parse tree. No feature ships without
answering *what does this mean when it is wrong* — the answer being a mark that
downstream analysis can see past. This is a permanent constraint on the design, in the
same sense that "no macros" and "one mechanism per job" are.

**2. Effects are marked too.** A misused capability becomes a mark in the capture set
rather than an error that stops effect inference, so `wzi effects`, `wzi capabilities`
and the manifest still answer on a program whose `uses` clause is wrong. Without this
the rule is half-kept: types would be total and effects would not, and the effect system
is exactly what the manifest and the AI queries read. A 2026-08 search found no published
work extending marking to effects ([review](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/archive/review-2026-08-24.md) — a search, not a
proof of absence); on that reading this is Wizzy-first territory, and either way it is
implementation work, not research.

**3. `context_for(hole)` joins the query API.** One query assembles what is needed to
fill a gap: the expected type, what is in scope, and the *semantically* related
definitions — the ones that bear on this hole — rather than lexically nearby text.
Measured to beat plain retrieval (ChatLSP, OOPSLA 2024). It is buildable on machinery
that exists: holes, types, scope and the call graph are all already queries.

**4. Two theorems join the Lean track, with no release gate.**

- *Totality:* marking succeeds on every parse tree. The recipe is mechanized (POPL 2024
  distinguished paper, Agda, in production in Hazel — `cited`, and Hazel's; for Wizzy's
  core this is not yet `specified`).
- *Incremental ≡ batch:* the answer `wzi lsp` gives after an edit is the answer a
  from-scratch check would give. No language has proved this about a production
  incremental checker; the OOPSLA 2025 distinguished paper is the recipe.

They sit beside the DRF theorem on the theory track, not in front of a milestone.

## Why not a release gate

[ADR-0016](0016-corpus-split-and-gates.md) gates the roadmap on evidence — a program
that should work and does not — and a Lean mechanization is not that kind of evidence.
Making the theorem block v0.3 would stall a language that already behaves correctly in
order to prove that it does. The rule is what changes behaviour; the theorem confirms
it. Committing to the rule now is what is expensive to retrofit, and it is what this ADR
buys.

## What is set aside

**Decoding-side queries** — `realizable(prefix, property)`, checker checkpoint and
rollback, constrained token emission — are recorded as researched and not taken. The
research is real (ChopChop POPL 2026; Hydra; CRANE), and the payoff lands inside an
inference server's decoding loop, which Wizzy does not own and should not chase. The
verified negative result matters here too: naive constraint masking measurably degrades
model reasoning. **Revisit if** Wizzy ships or embeds an inference path of its own, at
which point the language-side oracle is already built and only the loop is missing.

## Consequences

- The spec gains a stated law, and [design/formal.md](../design/formal.md) gains two
  theorem slots.
- `{error}` stops being an implementation detail and becomes the surface name of a mark;
  a diagnostic that surfaces one carries its provenance — what was marked, and why.
- Effect marking changes `wzi effects` and `wzi capabilities` from "answers when the
  program checks" to "always answers", which is what an auditor and an agent both need.
- The permanent tax is real: every future feature proposal must answer the marking
  question before it is accepted.

## Revisit if

The tax proves to bite a feature that is clearly worth having and genuinely cannot be
marked. That would be evidence the rule is drawn too strongly, and the response is a
superseding ADR naming the feature — not a quiet exception.
