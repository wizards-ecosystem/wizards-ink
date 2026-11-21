# ADR-0085: The Core Gate Is an Executable Relation

- Status: accepted
- Date: 2026-08-27
- Amended by: [ADR-0174](0174-evidence-lives-outside-the-tree-and-a-declaration-is-a-page-plus-a-tag.md),
  [ADR-0204](0204-the-core-gate-is-an-exhaustive-match-and-corpus-coverage.md)
- Amends: [ADR-0042](0042-theory-sequencing.md)

## Problem

ADR-0042 makes a written core calculus the v0.3 gate and requires every guarantee to name
its evidence class. `docs/formal/core.md` labels everything `specified`, then says its
elaboration is a sketch and gives prose rather than transitions for channels, task stores,
cancellation, scope exit, resources, panic cleanup, and marks with unknown authority.
Its exclusivity rule also refers to an undefined `reads` function.

A table of intended elaborations is useful design prose and is not a calculus. Calling it
specified makes the evidence label unable to distinguish a rule someone can apply from a
paragraph that still needs a rule.

## Decision

**Wizzy Core satisfies the v0.3 gate only when it defines an executable mathematical
relation for the shipped surface.** “Executable” means a reader can determine the next
configuration or the exact permitted nondeterministic choices without consulting the Rust
implementation.

The gate requires all of the following:

1. a closed grammar for terms, values, places, types, summaries, errors, and machine
   configurations;
2. complete static judgments, including lexical capture, exclusivity reads, structural
   linearity, `Data`/`Copy`, and unknown marks;
3. evaluation contexts or an equivalent abstract machine that fixes evaluation order;
4. transitions for function calls and writeback, constants, panic, structural cleanup,
   cancellation, scopes, tasks, channel queues, deadlock, and process termination;
5. capability operations and the authority/facet projection once the capability runtime
   is in the version being gated;
6. a total surface-elaboration definition for every shipped expression and declaration,
   with sugar allowed to reference a normative chapter only when that chapter gives the
   complete expansion;
7. conformance fixtures indexing each rule to both execution backends or to the checker
   when the rule is static.

A section that has only a grammar or an intended property is labeled `draft`, which is not
an ADR-0042 evidence class and makes no guarantee. A property becomes `specified` only
when every definition it quantifies over meets the list above. `argued`, `mechanized`, and
`assumed` keep ADR-0042's meanings.

The gate is checked by the foundation law matrix and a test: every `specified` Core
property names the rule sections and fixtures that constitute it; every shipped construct
appears in the elaboration/rule index. The test cannot prove the math, but it prevents a
missing transition from being hidden behind one blanket evidence label.

Until that check passes, ROADMAP reports the calculus gate as open and no capability
runtime is called v0.3-complete. Implementation may proceed on earlier, independently
governed compiler work; it may not use future Rust behavior as the missing language law.

## Rationale

The repository's implementation gates are executable: a program runs or it does not, and
two backends agree or they do not. This decision gives the theory gate the same failure
shape without requiring a proof assistant. It preserves ADR-0042's sequencing and corrects
only the threshold that an incomplete draft had claimed to cross.

Reclassifying the draft is not demoting the formal track. It is what makes `specified`
mean enough for a later proof to have a statement. A theorem over undefined cancellation
or an unspecified channel store is not merely unproved; it has no fixed proposition yet.

## Revisit if

A complete declarative semantics cannot be made executable without obscuring the language.
The replacement may use an equivalent reference interpreter or machine-readable relation, but it
must retain complete coverage, fixed evaluation order, and rule-to-fixture traceability.
