# ADR-0087: Public Opaque Types Carry the Copy Contract

- Status: accepted
- Date: 2026-08-29
- Amends: [ADR-0081](0081-opaque-types-seal-construction.md)
- Amended by: [ADR-0179](0179-a-function-type-parameter-is-copyable-unless-marked-resource.md) (a type parameter is unrestricted, so the contract is checked with every parameter copyable, and outside its module the type is copyable exactly when its arguments are)

## Problem

ADR-0081 seals construction and representation behind an opaque name and says structural
copyability remains unless the declaration is `resource`. That leaves one contradiction
open: a public ordinary `opaque` type whose hidden representation is structurally linear
would present a copyable public mode while its representation cannot honour it. Importers
would move values the defining module believes it duplicated, or duplicate values the
linear checker believes are one.

## Decision

A public ordinary opaque declaration is well formed only when its hidden representation is
structurally `Copy` under the declaration's bounds. Opacity may hide representation, not
falsify the public mode contract. Hidden linear state therefore requires `opaque
resource`; a module-private opaque declaration remains transparent to its only possible
users and may be structurally linear.

The check runs at the declaration, for every substitution its bounds admit, and reports
`opaque-copy-contract`. Bounded generics whose bounds imply `Copy` satisfy the contract;
an unbounded generic field violates it, because some instantiation is linear.

## Consequences

- The public mode of an opaque type is a fact importers can rely on without seeing the
  representation, which is what ADR-0081's sealing is for.
- Normative text lives in [modules](../spec/09-modules.md) and
  [the Core relation](../formal/core.md); the declaration-site fixtures under
  `opaque_copy_contract_is_checked_at_the_declaration` hold the rule.

## Revisit when

A future mode system gives opaque declarations an explicit public mode annotation, at
which point the structural inference this contract pins could be replaced by a declared
one.
