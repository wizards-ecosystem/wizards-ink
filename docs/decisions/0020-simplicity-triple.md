# ADR-0020: Interpolation-Only Strings, UFCS, Minimal Tuples

- Status: accepted
- Date: 2026-08-23

## Problem
Continuing the one-loop simplification hunt (ADR-0019), three "two features that are
secretly one" candidates were examined with the language owner: string `+` vs
interpolation, methods vs free functions, and tuples vs anonymous structs.

## Decisions

**1. String `+` is removed.** `+` (and `+=`) are purely numeric. Strings are built two
ways, both good: interpolation (`"{first} {last}"`) for combining, and
`parts.push(piece)` + `parts.join(sep)` for accumulating — which is also the fast path.
The classic accidental-O(n²) loop-concatenation bug becomes unwritable. `a + b` on
strings produces a diagnostic pointing at `"{a}{b}"`.

**2. Methods and functions unify via UFCS.** `a.f(b)` is exactly `f(a, b)` — the dot
resolves among in-scope functions whose **first parameter type** matches the receiver.
There is no separate method concept, no `impl` blocks in v0.1; the stdlib's dot-callable
operations (`xs.len()`, `s.trim()`) are ordinary functions, and user functions chain
identically (`shape.scaled(2.0).area()`). A function whose first parameter is `inout`
is dot-callable on a `var` lvalue (`xs.push(7)`) — the receiver position is the
explicitness. Autocomplete after `x.` lists exactly the in-scope functions accepting
`x`'s type. Proven in Nim and D; the type-directed resolution rule avoids their
namespace-pollution complaint.

**3. Tuples stay minimal (status quo confirmed).** Positional, first-class enough to
store, accessed by destructuring only (no `.0`/`.1`, no labels). The moment names would
help, a one-line struct is the answer. Labeled tuples (a near-duplicate of structs) and
syntax-only tuples (a restriction that leaks into generics) were both rejected.

## Rationale
Chosen by the language owner, same principle as ADR-0019: when two constructs are one
construct, ship one. String-`+` removal makes `+` monomorphic-numeric (crisper inference
and errors) and closes a performance trap. UFCS resolves an inconsistency (builtins had
methods, user code couldn't) *without* adding impl-block grammar, and makes user code
read like stdlib code. Tuples were already at their minimum.

## Revisit if
UFCS: if type-directed resolution produces confusing ambiguities in the corpus (two
in-scope functions, same name, same first-param type — currently a compile error
demanding qualification), the fallback is module-qualified dot-calls, not impl blocks.
String `+`: no revisit anticipated. Tuples: labels reconsidered only if the corpus shows
struct-per-return boilerplate dominating real code.
