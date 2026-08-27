# ADR-0076: Nullary Variants Are Values, Not Calls

- Status: accepted
- Date: 2026-08-26
- Amends: [ADR-0050](0050-construction-and-patterns.md)

## Problem

ADR-0050 says a struct and a variant with the same bare name are ambiguous and that
qualification resolves the collision. Qualification can name the variant, but Wizzy has no
self-module qualifier for the struct. The rule therefore makes some valid declarations
inaccessible:

```wzi
struct Red {}
enum Color { Red }

let value = Red()       // both names have zero fields or payloads
```

The same omission affects a bare first-class constructor. If a payload-free variant can be
treated as `fn() -> Color`, expected function type silently changes an enum value into a
callable. Conversely, rejecting every struct/variant name collision would discard
ADR-0050's deliberate use-site ambiguity policy to solve one edge.

## Decision

**A payload-free variant is a value and is never callable.** `Color.Red` or a uniquely
resolved bare `Red` constructs it. `Red()` does not; when a zero-field struct of that name
is in scope, the call constructs the struct. An expected `fn() -> Color` does not eta-expand
the unit variant.

A payload-bearing variant remains a first-class constructor function. This preserves
ordinary higher-order code such as `[1, 2].map(Some)`.

One struct and one variant with the same bare name are resolved by explicit syntax first:

- a qualifier selects the variant;
- any construction or pattern field label selects the struct;
- `..` in a pattern selects the struct;
- a bare payload-free variant has value shape, while `Name()` has call/struct shape;
- otherwise the ordinary written input shape may reject one candidate, and two viable
  meanings are `ambiguous-variant`.

For a bare non-call name where a struct constructor and variant value or constructor remain,
an already-known expected type may reject a genuinely incompatible candidate. Without such
a constraint the use is ambiguous. This is not general expected-type name resolution: it is
the final compatibility check between the two declarations already named by the same local
syntax.

Two enum variants with the same bare name remain unconditionally ambiguous, regardless of
expected type, payload arity, or call arguments. Adding a second local enum therefore turns
an old bare use into an error, never a different program. Imported variants are not bare
candidates; they remain qualified through their explicit import binding.

In patterns, bare `Red` matches a nullary variant. `Red()` is a zero-field struct pattern
when that struct exists; writing parentheses around a nullary variant is an arity error that
teaches the value spelling. Uppercase recovery never turns either form into a binding.

## Rationale

The value/call distinction already exists in the runtime: a unit variant is represented as
the enum value, while a payload variant has construction work left to do. Making that
distinction visible closes the collision without a new qualifier or a declaration ban.

Rejecting all struct/variant collisions was refused because ADR-0050 intentionally permits
them and diagnoses only an ambiguous use. A self-module qualifier was refused because it
adds path syntax for one corner and leaves `Red()` visually unexplained. Giving structs
unconditional priority was also refused: it would silently retarget an existing variant
call when a struct is added. Viability may prove that one written meaning does not fit; it
may never choose between two that do.

The stronger rule for two variants preserves ADR-0050's action-at-a-distance guarantee.
Expected-type disambiguation there would let adding or changing surrounding annotations
silently select a different enum. A struct and variant have distinct construction syntax
available; two variants do not.

## Revisit if

A real program needs a unit variant as a zero-argument function value. The explicit escape
is already `fn() { Red }`; a superseding record must show why that closure is material noise
worth making every nullary enum value callable.
