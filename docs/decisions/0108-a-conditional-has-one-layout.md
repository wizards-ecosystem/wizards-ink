# ADR-0108: A Conditional Has One Layout

- Status: accepted
- Date: 2026-08-30
- Amends: [ADR-0060](0060-formatter-frozen.md)

## Problem

The formatter gave every inline-capable `if` branch its own layout group. A branch with a
hard line forced its siblings to break, but a branch that broke only because it exceeded
the remaining width did not. Canonical output could therefore mix
`if condition { short }` with a multiline `else`, or the reverse. The same source shape
changed appearance depending on which branch happened to be longer and where the
conditional was embedded.

ADR-0060 freezes one formatter style but did not decide this layout edge. Existing corpus
examples demonstrated the asymmetry; they did not justify it.

## Decision

**One `if`/`else if`/`else` chain owns one layout group.**

- If the complete chain fits at its actual position and no branch contains a required
  break, every single-expression branch is inline.
- Otherwise every inline-capable branch is multiline. A branch with several statements,
  control flow, or a comment already requires that result.
- Every arm of an `else if` chain participates in the outer chain's decision. The nested
  `if` does not start an independent branch-layout group.
- A short conditional that fits remains `if condition { value } else { other }`.

This is formatting only. It changes no syntax tree or program meaning, and the formatter's
round-trip, comment-preservation, width, and idempotence gates remain mandatory.

## Rationale

Branch symmetry exposes the control-flow structure: compact means the whole choice is
small, and multiline means the whole choice deserves vertical scanning. Independent
groups encoded an implementation detail—the order and remaining width at which a branch
was measured—into canonical source.

One enclosing pretty-print group is also the simpler mechanism. Branch blocks contribute
soft breaks to it; required breaks propagate normally. No post-render inspection, width
guess, branch-specific exception, or second formatting pass is needed.

The acceptance fixture covers a long first branch, a long last branch, an `else if` chain,
a multi-statement branch, and the compact case. The complete formatter corpus and
property suite gate syntax identity, comments, width, and idempotence.

## Revisit if

A real corpus shows that synchronizing a long chain obscures rather than clarifies it.
Any replacement remains one fixed style and must account for embedding width, comments,
and every arm of an `else if` chain without input-layout dependence.
