# Contributing to Wizzy

Wizzy is in the design stage. Contributions right now are *design work*: finding defects
in the spec, proposing better resolutions, writing example programs that stress the
syntax, and (soon) the Rust interpreter.

## How decisions get made

Every design fork is **decided**, not left open. The rules:

1. **No open questions in the docs.** A doc either records a decision or it doesn't ship.
   "We'll see" is not a design.
2. **Every decision gets a record** in [docs/decisions/](docs/decisions/) — numbered,
   dated, `Status: accepted`, stating the problem, the decision, the rationale, and what
   evidence would justify revisiting it.
3. **Decisions are revisitable, not relitigable.** To change one, open a superseding ADR
   that cites *new evidence* (a benchmark, a prototype, real programs that hurt). Taste
   alone doesn't reopen a decision.
4. **Design from programs inward.** A proposal that changes syntax or semantics must
   include example programs before it includes implementation notes. If the examples don't
   read better, the feature doesn't land.
5. **Evaluation criteria** for any feature (from [docs/vision.md](docs/vision.md)):
   human usability, AI usability, compiler inferability, safety, toolability, performance,
   complexity budget, composability, escape hatch. Favor deletion — a smaller coherent
   language beats a pile of interesting ideas.

## Decision record template

```markdown
# ADR-NNNN: Title

- Status: accepted | superseded by ADR-MMMM
- Date: YYYY-MM-DD

## Problem
What fork in the road is this, and why does it matter?

## Decision
One paragraph. Unambiguous.

## Rationale
Why this over the alternatives (name them).

## Revisit if
The concrete evidence that would justify a superseding ADR.
```

## Doc style

- Specs are normative: "is", "must", "traps" — not "could", "might", "ideally".
- Every code sample in every doc must follow every accepted ADR (samples are the first
  test suite the language has).
- Cross-link with relative Markdown links; keep chapters short enough to read in one
  sitting.

## Licensing

By contributing, you agree your contributions are dual-licensed under MIT OR Apache-2.0,
without any additional terms.
