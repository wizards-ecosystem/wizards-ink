# ADR-0116: Map Literal Collisions Are Explicit Abandonment

- Status: accepted
- Amended by: [ADR-0182](0182-scope-deterministic-leaves-the-language.md) (deterministic-owner analysis is gone; static effect analysis stays)
- Date: 2026-08-30
- Amends: [ADR-0095](0095-removing-a-map-entry-is-constant-time.md)
- Refines: [ADR-0025](0025-resource-cleanup.md),
  [ADR-0082](0082-linearity-is-structural.md)

## Problem

A map literal may contain keys that compare equal. The runtime inserted pairs in source
order and kept the last value, but replacing the earlier host representation did not run
Wizzy cleanup. A linear value displaced by `[1: first, 1: second]` therefore vanished
without `close`. The checker had transferred both operands to the aggregate, so no later
owner could repair the loss. Deterministic-scope analysis also omitted the cleanup task
owner.

Cleaning on each insertion would make an early collision observable before later literal
operands evaluate, contradicting the aggregate evaluation contexts. Rejecting duplicate
literal keys is not sufficient because computed keys can collide only at runtime.

## Decision

**A map literal evaluates every operand left-to-right, inserts pairs in written order, and
explicitly abandons displaced values at the completed literal reduction.**

- A later equal key replaces the stored key and value while retaining the first insertion
  position.
- Displaced values are retained in collision order. Their structural cleanup runs newest
  displaced value first before the map result is delivered.
- Only a statically linear value type enters structural cleanup planning. Replacing a
  copyable value releases its shared host representation directly, preserving constant-
  time copy-on-write replacement instead of walking the value graph for absent resources.
- The resulting map remains owned while this cleanup runs. If cleanup fails, every
  remaining displaced value and the pending map are cleaned under the ordinary primary
  and suppressed-failure rules.
- Static effect and deterministic-owner analysis includes every earlier value whose key
  can equal a later key. Precisely distinct scalar literal keys do not create a collision.
- Ordinary indexed assignment does not inherit this behavior. Assignment to a possibly
  live linear element remains a static error; assignment is never an implicit destructor.

## Rationale

The rule preserves the already-shipped last-value and insertion-order behavior while
making ownership explicit. Deferring cleanup gives all aggregate operands one evaluation
order on both backends. Treating the pending map like a primitive result reuses the single
cleanup and failure-suppression mechanism instead of introducing a map-specific unwind.

## Rejected

- **Let the host drop the replaced representation.** Host representation lifetime is not
  a language cleanup transition.
- **Clean immediately on collision.** Later key/value expressions would observe a
  different effect order from other aggregate construction.
- **Reject only syntactic duplicates.** Dynamic keys remain unsound, and equivalent
  structural keys need not have identical syntax.
- **Make map assignment close its old value.** This contradicts the linear assignment
  rule and hides ownership transfer in a statement whose result is `()`.

## Revisit if

Map assignment gains an ownership-preserving operation that returns the displaced value,
or literal construction becomes incremental in the language rather than only in a hidden
backend representation.
