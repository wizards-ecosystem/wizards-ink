# ADR-0092: A Dot-Call Reaches the Receiver Type's Home Module

- Status: accepted
- Date: 2026-08-29
- Amends: [ADR-0020](0020-simplicity-triple.md), [ADR-0021](0021-calls-and-constants.md)
- Amended by: [ADR-0120](0120-shadowing-yields-a-call-it-cannot-take.md) (shadowing is
  decided per call, not per name),
  [ADR-0249](0249-a-new-function-cannot-silently-retarget-a-call.md) (overlapping viable tiers are ambiguous)

## Problem

`p.area()` resolves against the current module and the prelude and nothing else. An
imported `pub fn` is never a dot-call candidate, so a function written directly beside the
type it operates on cannot be called on that type from anywhere else:

```wzi
// shapes.wzi
pub struct Box { side: Int }
pub fn area(b: Box) -> Int { b.side * b.side }

// main.wzi
let b = shapes.Box(side: 3)
b.area()             // error: no in-scope function `area` takes Box first
```

Three things are wrong with that, and only the third is a design question.

[spec/05](../spec/05-functions.md) describes candidacy as "in-scope functions" with no
module restriction, so the chapter and the compiler disagree. Its only worked
disambiguation, `geometry.area(x)`, is a collision that cannot occur under the implemented
rule, because two overlapping functions inside one module are already `duplicate-name` at
their declarations and the prelude has no name to qualify with.

And prelude functions chain from everywhere, so the rule a reader infers from the corpus is
that dot-calls work on any function. The rule they actually get is narrower and nothing
says so.

The design question is what the reader should have inferred. The
[self-hosting rehearsal](../../generated/README.md#rehearsal-evidence) makes it
concrete: a compiler is almost entirely cross-module calls, so nearly every dot-chain in
one becomes prefix-call form, and the language's headline call syntax is unavailable in the
program that matters most to it.

## Decision

**A dot-call's candidates are this module's functions, and the `pub` functions of the
module that declares the receiver's type.** The current module still shadows: if it has a
fitting function under the name, that is the call.

```wzi
b.area()             // shapes.area, because shapes declares Box
xs.map(f)            // the prelude, because the prelude declares List
```

- The **home module** of a nominal type is the module its `struct` or `enum` is declared
  in. Every other type — a type parameter, a tuple, a function type — has none, and
  contributes no candidates beyond the prelude.
- The prelude stays in the fallback set for every receiver, so nothing that resolves today
  stops resolving.
- Only `pub` functions cross. A private helper stays private, which is what `pub` is for.
- **Two fitting candidates still cannot arise.** A type has one home module, two
  overlapping functions inside one module are already refused where they are declared, and
  this module shadows. So the candidate set grows by at most one fitting function and the
  qualified spelling `shapes.area(b)` stays a readability choice rather than a repair.
- Nothing changes about *how* a candidate is judged.
  [ADR-0070](0070-dot-call-viability-is-input-local.md)'s input-local viability, argument
  labels, `inout` place rules and bound checking are untouched.

## Rationale

The decision is the *bound*, and the bound is the receiver's type rather than the import
list. That buys a property no wider rule has: **adding an import can never change what an
existing dot-call means**, because candidacy depends only on the receiver's type, which was
already fixed before any import was written. `use`-site extension methods do not have that
property, and the languages that shipped them have spent twenty years on the consequences.

It also adds **no new ambiguity at all**, which is why the shadowing rule is not a
convenience. Local shadowing already exists because a direct call and a dot-call must agree:
without it, `area(b)` would silently pick the local function while `b.area()` called the
same arguments ambiguous. Extending the fallback rather than the peer set keeps that
agreement, and since a type has one home module and overlapping functions inside a module
are refused at their declarations, no receiver ever ends with two fitting candidates.

That also settles the chapter's `geometry.area(x)` example, which described a function
collision that could not occur. It stays unreachable, and the chapter now says so: the
qualified spelling is how a reader names the module they mean, not how they repair an
ambiguity.

This is where the field has converged. Koka resolves `x.f` in the namespace of `x`'s type.
Rust finds inherent methods with no import and requires one only for traits, which are the
open extension point. Swift's methods travel with the type and its module-scoped extensions
require the import that names them. The two languages that made UFCS unbounded, Nim and
early D, both spent effort narrowing it afterwards, and C#'s namespace-scoped extension
methods are the standard cautionary example of resolution that moves when an import moves.

The cost is stated plainly: a helper in a third module that takes an imported type is not
dot-callable, and is written `utils.twice(b)`. That is exactly Rust's rule for foreign
types, it is the price of the monotonicity above, and the escape hatch is the one the
language already has, which is to put the function beside the type or to write the call.

The alternative of making every imported module contribute candidates was refused for the
monotonicity property alone. Keeping the module-local rule and correcting the chapter was
refused because the chapter's reading is the one the corpus teaches and the one the
rehearsal needed, and because it would leave the language's headline call syntax unusable
across the boundary a compiler lives on.

## Revisit if

Real programs want to extend a foreign type often enough that `utils.twice(b)` is material
boilerplate. The answer is then a declared extension point with a name — the shape traits
would take — never an unbounded widening of the candidate set, because the monotonicity
above is the property being bought.

**Amended 2026-12-28 by [ADR-0249](0249-a-new-function-cannot-silently-retarget-a-call.md).**
The home module and prelude still bound candidacy, so imports cannot change a dot call.
A local function and a farther candidate that both accept the call now produce
`ambiguous-call`. The prior local-shadowing and no-ambiguity claims no longer apply to
that overlap.
