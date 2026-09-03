# ADR-0070: Dot-Call Viability Is Input-Local

- Status: accepted
- Date: 2026-08-26
- Clarifies: [ADR-0049](0049-callable-fields.md)
- Extended by: [ADR-0120](0120-shadowing-yields-a-call-it-cannot-take.md) (viability also
  decides which tier holds the name)

## Problem

[ADR-0049](0049-callable-fields.md) says a callable field and a UFCS function are viable
when they accept the receiver and written arguments. Implementing that rule exposed a
tempting extension: use the expected result type to eliminate a candidate too.

```wzi
struct Handler {
    f: fn() -> Float
}

fn f<T: Hash>(_handler: Handler) -> T {
    panic("unreachable")
}

let handler = Handler(f: fn() -> Float { 1.5 })
let value: Float = handler.f()
```

The annotation makes the field result fit and makes the UFCS result fail its `Hash`
bound. That looks like a small improvement. It is not a local rule once the expected
type is inferred rather than written. A later list element, operator, branch, enclosing
call, interpolation format, map-key requirement, index, member lookup, or later use of a
binding can constrain the same result. Closures add lexical scopes and capture state. Two
colliding calls can constrain each other and admit more than one globally valid meaning.

The implementation evidence produced false choices and false ambiguities in every one of
those shapes. Exact surrounding-context viability would require replaying whole
expression regions and solving connected disjunctive choices, not improving a call
probe.

## Decision

**Dot-call viability stops at the call's inputs.** A field candidate is viable when the
field has function type and its explicit call accepts the written arguments. A UFCS
candidate is viable when its explicit call accepts the receiver first and the written
arguments after it.

“Accepts” includes every rule on those inputs: arity, labels, defaults, argument types,
generic bounds determined by inputs, closure inference and escape, `inout` place and
mutability requirements, and exclusivity. The candidates are checked independently;
constraints, diagnostics, captures, or checker state from one probe never reach the
other or the committed call.

A collision inside a candidate's written argument is an input-inference boundary. The
checker does not recursively choose that inner collision using context supplied by the
outer candidate. Failures causally downstream of that unknown choice cannot eliminate the
outer candidate, but independent inputs remain definitive: arity, labels, `inout`, sibling
types, and input obligations can still reject it. A parser mark anywhere in the inputs is
always invalid and takes precedence. Once the author spells the outer call explicitly,
ordinary checking resumes and can resolve or diagnose the inner call with that selected
context.

Result information does not participate. In particular:

- an expected result type does not eliminate a candidate;
- parent expressions, sibling expressions, and later uses do not eliminate a candidate;
- formatting, trait, collection-key, resource, effect, and linear-flow checks outside
  the call do not eliminate a candidate;
- a result-only type parameter that the inputs do not infer remains potentially viable.

Exactly one input-viable interpretation is called. Two are
`error[ambiguous-call]`; neither keeps ADR-0049's ordinary field/call diagnostic. After
the author writes an explicit spelling, normal checking continues and may diagnose that
choice's result or its later use.

The two spelling edits are `MaybeIncorrect`, not `MachineApplicable`. Each edit performs
the requested rewrite exactly, but the compiler does not know which meaning the author
wants and `wzi fix` must never choose or combine them.

## Rationale

This is the smallest rule whose answer is independent of traversal order. Reversing list
elements, adding a later constraint, or changing which branch the checker visits first
cannot silently change a field call into UFCS or vice versa. Importing a new matching
function still changes an existing short call only into an error, which is ADR-0049's
safety property.

Using a written annotation only was rejected because “written” is not stable after types
flow through a generic parameter or collection element; preserving provenance would be a
second contextual type system. Using every enclosing constraint was rejected because the
counterexamples require disjunctive region inference, scope replay, and connected-choice
solving for a rare spelling collision. Choosing whichever candidate becomes concrete
first was rejected because it makes source order semantic.

Recursively probing a collision inside every outer candidate was also rejected. A chain of
nested collisions made the checker branch about three ways at each level in measurements,
approaching `3^depth`. Memoizing by expression ID is unsound: the same inner call can be
checked under different closure parameter types, escape expectations, captures, and place
requirements supplied by the outer candidates. Making the containing candidate potential
is the bounded, context-independent boundary; the explicit outer spelling supplies one
real context before the inner collision is checked normally.

Potentiality therefore follows only the inference events downstream of the nested call;
it does not excuse an unrelated sibling failure. Before probing, one exhaustive syntax
walk over the written inputs records parser marks and lexical binding uses. The walk tracks
block, closure, loop, and match binders by declaration identity, including bindings a probe
has not created yet, and memoizes descendant call summaries. It caches no candidate types,
tables, or captures: that is the contextual state whose reuse was rejected above. One walk
therefore serves every nested boundary without repeatedly walking suffixes or cloning the
probe history, keeping both deep and wide collision inputs proportional to their syntax.

The cost is deliberate conservatism: an explicit result annotation can prove that one
choice will later fail, yet the short spelling remains ambiguous. The diagnostic already
provides both explicit spellings, and choosing one is the honest point at which result
inference and later validation resume.

## Revisit if

A real corpus shows input-compatible field/UFCS collisions frequently enough that explicit
selection is material boilerplate, and a single principled disjunctive inference mechanism
has independent uses elsewhere in the language. A collection of special parent
obligations is not sufficient evidence.
