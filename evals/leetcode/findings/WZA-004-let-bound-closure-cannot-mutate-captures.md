<!-- WZAUDIT: open predictability finding. See evals/leetcode/README.md. -->

# WZA-004: Stored closure capture expectations

WZA-004 remains open under G-136. The checker treats a closure stored in a local binding
as escaping, even when that local is only called in its own frame. It captures immutable
copies, so writing a captured variable is `escaping-capture`. This is the current
conservative behavior, not a newly qualified result or permission to expand captures.

- Severity: P2
- Kind: semantic predictability gap
- Owners: G-022 for checker ownership; G-136 for the open predictability study (G-030 before
  [ADR-0166](../../../docs/decisions/0166-the-reader-study-gates-the-public-preview.md)), as mapped
  by the [audit integration reference](../../../docs/research/audit-suite-integration-2026-09-05.md#ownership-in-the-existing-program).
- Law: [closure capture rules](../../../docs/spec/05-functions.md#closure-capture-rules)
  and [ADR-0018](../../../docs/decisions/0018-research-pass-refinements.md).
- Source: ordinary closure expressions enter inference as escaping in
  [the expression walker](../../../crates/wizc/src/check/infer/walk/expressions.rs); capture
  mutability is enforced by [the binding owner](../../../crates/wizc/src/check/infer/bindings.rs).

The [probe](../probes/diag_let_bound_closure.wzi) binds `add` to a closure that writes
`total`, then calls it in a loop. The [historical probe result](../REPORT.md#latest-source-bound-run-at-0f3049a)
records its rejection at `0f3049a`. An inline callback passed to a non-escaping parameter
can mutate an enclosing `var`; the existing [closure controls](../../../crates/wizc/tests/check.rs)
cover that distinction. A top-level function can instead receive explicit `inout` state.

The spec explains non-escaping callback parameters and immutable escaping captures, but
its phrase "kept for later" does not explicitly classify a closure stored by `let` and
only called locally. Resolve that reader-facing distinction through the existing
[G-136 acceptance](../../../ROADMAP.md): six independent experienced programmers,
sixteen unfamiliar snippets with executable answer keys, source then normal tools, and
recorded reasoning, confidence and disagreements. The row's repair and follow-up triggers
remain unchanged. This finding supplies an input to that study; it does not fulfill it.

Any expansion of capture behavior requires the ordinary design process. Documentation
cleanup neither adopts broader escape inference nor declares G-136 held.
