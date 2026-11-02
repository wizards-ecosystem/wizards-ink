# ADR-0158: A local interface argument owns its conformance

- Status: accepted; implemented as G-057: `try` converts a differing error through its one `ConvertsTo` conformance on the `Err` path, and a local nominal interface argument owns a conformance ([record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/m1-surface-completion-2026-10-15.md))
- Date: 2026-10-10
- Amends: [ADR-0133](0133-an-interface-is-conformed-to-explicitly.md), its conformance ownership and standard error-conversion clauses

## Problem

An application must propagate a standard-library error into its own error type. The
original ownership rule admits conformances only where the receiver type or interface
is owned. The application owns neither a standard error nor the standard conversion
interface, so that rule prevents the conversion for which the interface was accepted.
The owner's M1 plan admits ownership through a local nominal interface argument while
preserving unique resolution and overlap rejection.

## Program

The [interface error-conversion crucible](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/explicit-interfaces-2026-10-02.md)
is extended at G-057 to propagate a filesystem error into a local `AppError`. The
required use site stays ordinary `try`:

```wzi no-parse
fn read_config(path: String) -> Result<String, AppError> uses fs.read {
    Ok(try fs.read(path))
}
```

The example shows the planned conversion use site, not a current passing program.

## Decision

`ConvertsTo<Target>` is the single standard error-conversion interface. Its ordinary
`convert` requirement consumes the source value, returns `Target`, and admits no
authority. Same-type `try` propagation is direct. When error types differ, `try`
resolves one coherent conformance and calls its checked requirement only on `Err`,
transferring the error's ownership once. There is no conversion search chain, special
list of standard errors, or conversion on the `Ok` path.

A conformance may be declared by the owner of its receiver type, its interface, or a
nominal type used directly as an interface argument. Thus the owner of `AppError` may
declare a standard error's `ConvertsTo<AppError>` conformance. Aliases are expanded
before ownership is tested and confer no ownership themselves. A type parameter or a
foreign container merely containing a local type does not establish local nominal
ownership. Existing generic applicability remains subject to overlap rejection.

There must be exactly one applicable conformance for a receiver and fully instantiated
interface across the program's package graph. The additional ownership case grants
permission to declare; it never chooses between overlapping declarations. Competing
conformances, including ones involving two locally owned interface arguments in different
packages, are rejected rather than resolved by import or link order.

## Rejected

- A wrapper for every foreign error: it prevents ordinary propagation without a manual
  match at every call, leaving the accepted standard conversion mechanism incomplete.
- Privileged compiler conversions for standard errors: local and generic errors would
  follow a different mechanism.
- First applicable or shortest conversion chain: it makes meaning depend on declaration
  order or a search graph and can silently choose a different conversion after an update.

## Interactions

- Memory: one consuming requirement call owns the error on success and abnormal exit.
- Effects and authority: the conversion requirement is authority-free; an effectful
  implementation is rejected even inside an effectful enclosing function.
- Concurrency: suspension and cleanup facts remain ordinary checked call summaries;
  cancellation and panic cannot duplicate the propagated value.
- Tooling: diagnostics identify missing or overlapping conformance and the selected
  conversion declaration. Rename follows ordinary nominal identities.
- Native and component boundaries: none at M1; later bindings follow the same rule.
- Self-hosting: compiler phases can propagate local diagnostic/error types without adapters
  at every call site.

## Migration status

M1 before the baseline. This amends accepted future conversion behavior; current
same-type propagation remains unchanged. Conformance permission and implicit error
conversion are implemented together with their coherence tests, not as an unchecked
special case in `try`.

## Acceptance

G-057 covers same-type propagation, standard-to-local, local and generic conversion,
cross-module lookup, aliases, missing and overlapping conformances, two competing
argument owners, authority violations and `Ok` paths that never call conversion.
Resource-bearing errors have success, ordinary failure, cancellation and panic witnesses
where the path exists, with independently observed exactly-once cleanup.

## Rationale

The local target supplies a stable owner for the conversion. This is one explicit
conformance mechanism with an additional ownership case, not a second dispatch path.
Global overlap rejection remains necessary even when every declaration has an owner.

| Subtraction row | Assessment |
| --- | --- |
| Thesis contribution | Coherent ordinary error propagation across abstraction boundaries |
| Real-program demand | Interface error crucible and compiler phase errors |
| Soundness surface | Specified coherence, authority and consuming-call ownership |
| Compiler complexity | Ownership check plus existing witness selection at `try` |
| Runtime trusted-base growth | No new primitive; checked ordinary calls |
| Interaction count | Existing errors, effects and cleanup intersections |
| Tooling burden | Selected witness and actionable ambiguity diagnostics |
| Migration cost | Pre-baseline expansion of admitted conformances |
| Deletion alternative | Manual `match` and wrapper conversion at every propagation site |

Removing this ownership case blocks the accepted standard-to-local conversion program;
adding implicit conversion elsewhere is unnecessary.

## Revisit if

A concrete package graph exposes an overlap that the rule cannot reject coherently, or
an accepted conversion program needs a different ownership case. Preserve the failing
graph and revise the rule before admitting it.
