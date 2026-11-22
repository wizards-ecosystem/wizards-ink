# ADR-0156: Struct updates start with the base

- Status: accepted; implemented as G-044 on the tree walker, VM and native tier, with the rehearsal witness in `generated/selfhost/src/fold.wzi` ([record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/m1-surface-completion-2026-10-15.md))
- Date: 2026-10-10
- Amends: [ADR-0136](0136-six-ergonomic-changes-close-the-syntax-faucet.md) decision 5 and [ADR-0066](0066-one-symbol-one-job.md)
- Supersedes: [ADR-0050](0050-construction-and-patterns.md), only its prohibition of `..` in construction

## Problem

ADR-0136 accepted a struct update mechanism but reserved its spelling. Compiler
transformations must replace one field while retaining the rest of an AST node.
Introducing a mutable binding for that expression exposes an implementation step at
every use site. The owner's M1 plan selects base-first construction after considering
the existing claims on `with` and the cost of a second compiler-defined call mechanism.

## Program

The [compiler rehearsal](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-15-m2/generated/selfhost/src/ast.wzi) is the acceptance program.
This AST transformation is the form the rehearsal's
[folding pass](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-15-m2/generated/selfhost/src/fold.wzi) now runs:

```wzi no-parse
let transformed = FnDecl(..decl, body: new_body)
```

The existing alternative is to copy `decl` into a mutable local and assign its `body`.
The new form expresses the result as one value and retains the declared struct type.

## Decision

`Type(..base, field: replacement)` is the sole compiler-defined struct update spelling.
The base is the first argument and occurs exactly once. It is evaluated once, followed
by replacements in source order from left to right. Replacements use the existing
field-label rules; duplicate and unknown fields are errors. The base has the constructed
struct type, including its generic arguments. There is no compiler-defined `.update`
operation and no additional `with` form.

The update obeys ordinary field visibility, construction opacity, value semantics and
structural linearity. It grants no access to hidden fields. Resource fields are moved
under the existing ownership rules; it does not duplicate a resource or discard an
unconsumed obligation. Failure while evaluating replacements retires acquired values
through ordinary cleanup. Reuse of unique storage is an unobservable optimization.
The formatter uses the constructor layout, with `..base` first in both flat and broken
forms. Patterns keep their existing terminal `..` omission marker.

## Rejected

- `base.update(...)`: a compiler-defined operation with field-name behavior that ordinary
  UFCS functions cannot express, and a collision with user functions named `update`.
- Another `with` spelling: both capability attenuation and capability mocking already
  use that word; neither describes construction from an existing value.
- Base last: the source order would obscure the accepted base-first evaluation order.

## Interactions

- Memory: ordinary COW and partial-move rules apply; no lifetime or ownership annotation.
- Effects and authority: base and replacement expressions contribute their ordinary summaries.
- Concurrency: panic and cancellation retain ordinary ownership and cleanup obligations.
- Tooling: AST, lowering, rename, diagnostics and formatter share one constructor form.
- Native and component boundaries: none; existing representation rules apply.
- Self-hosting: AST transformations are the required compiler witness.

## Migration status

M1 within D17's single pre-baseline reconciliation. The spelling is implemented on the
tree walker, VM and native tier. No compiled program is reinterpreted and no migration
epoch is introduced.

## Acceptance

G-044 and the joint G-055 gate cover generic, nested and opaque structs, duplicate labels,
partial moves, resource replacement, evaluation order, ordinary failure, panic and
cancellation, COW twins, malformed syntax and formatter idempotence. The rehearsal
must compile and execute an AST transformation using the form before it is called shipped.

## Rationale

ADR-0066's third-job revisit condition is triggered. Inside a constructor, `..base`
reads as the remaining fields supplied by that value; inside a pattern, terminal `..`
means the remaining fields are ignored. Range expressions retain two bounds. This
contextual distinction avoids near-identical dot tokens, but reader-study evidence
must still validate it.

| Subtraction row | Assessment |
| --- | --- |
| Thesis contribution | Ordinary value transformations without exposing storage reuse |
| Real-program demand | Compiler rehearsal AST updates; G-044's accepted program |
| Soundness surface | Specified evaluation, field visibility, moves and cleanup |
| Compiler complexity | One constructor extension across parser, lowering and formatter |
| Runtime trusted-base growth | No new unsafe primitive required |
| Interaction count | Existing memory and cleanup intersections; no new matrix category |
| Tooling burden | Field-aware completion, rename and one canonical layout |
| Migration cost | Pre-baseline corpus reconciliation; no pinned project |
| Deletion alternative | Mutable local plus assignment, with the use-site cost shown above |

The accepted update mechanism serves the compiler program; a second spelling does not.

## Revisit if

The executable rehearsal reveals an ownership or readability defect, or two independent
study readers materially misunderstand base evaluation or retained fields. A replacement
requires a program and superseding record, not an alternate spelling beside this one.
