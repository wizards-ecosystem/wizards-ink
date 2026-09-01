# ADR-0050: Construction and Patterns Use One Spelling

- Status: accepted
- Date: 2026-08-25
- Amends: [ADR-0017](0017-call-syntax-constructors.md)
- Amended by: [ADR-0076](0076-nullary-variants-are-values-not-calls.md),
  [ADR-0079](0079-one-explicit-type-application.md), and
  [ADR-0093](0093-an-import-may-name-a-type.md)

## Problem

Two asymmetries between building a value and matching one, both found while assembling the
syntax slate.

**Variants.** Construction requires `Color.Red`; patterns accept bare `Red`. But `Some`,
`None`, `Ok` and `Err` construct bare, being prelude values — so the rule a learner induces
on day one is false for every enum they write. The diagnostic half was taken earlier: a
bare name that is a variant of an enum in scope is answered with `did you mean Color.Red?`
rather than the nearest prelude function by edit distance. The asymmetry itself stood.

**Struct fields.** Construction requires every label — `User(id: 1, name: "Ada")`, and
leaving one out is `missing-fields`. A pattern accepts positional shorthand *and* a label
with a rest: `User(id, name)` and `User(name: n, ..)` both compile. The chapter documented
neither while claiming patterns "mirror call-syntax construction", which was the false part
and has been corrected.

## Decision

**1. A bare uppercase name is a variant, in expressions and in patterns alike.** It
resolves against the enums **declared in this module, imported by type name, plus the
prelude**. An enum reached only through a module import remains qualified.

```wzi
enum Color { Red Blue }

let c = Red                  // ok
let o = Some(3)              // the same rule, not a special case
match c { Red => ... }       // the same rule
let c = Color.Red            // always ok
let s = http.Status.Ok       // module import: qualified
// import http.Status as Status would also make bare Ok a candidate
```

When two enums in scope declare the same variant name, that is always
`error[ambiguous-variant]`, resolved by qualifying. A variant and a struct with the same
name follow [ADR-0076](0076-nullary-variants-are-values-not-calls.md): explicit labels,
qualification and value-versus-call shape may leave one meaning; two viable meanings are
still ambiguous. A declaration elsewhere can turn code into a compile error, never into a
different program.

**2. Bare-name shorthand works in construction as well as in patterns.** In `Name(...)`, a
bare name means `name: name`.

```wzi
let u = User(id, name)               // shorthand
let v = User(id: 1, name: "Ada")     // full labels
let w = User(id, name: "Ada")        // mixed

match u {
    User(id, name) => ...
    User(name: n, ..) => ...
}
```

There is no `..` in construction. Functional update is what value semantics already gives:
`var u2 = u1` then assign.

Variant patterns stay **positional**, because enum payloads are unnamed. Named things bind
by name, unnamed by position, and that follows from the type rather than from the syntax.

## Rationale

The complaint about variants was never the asymmetry as such — it was that the prelude
teaches a rule the language does not have. Making bare resolution the single rule is what
removes the special case: `Some` and `Red` become the same kind of thing.

Case being grammar ([ADR-0055](0055-naming-is-checked.md)) is what makes this safe. An
uppercase bare name cannot be a variable, so bare variants never collide with bindings. It
also removes a live hazard: pattern resolution was type-directed, so `match color { red =>
... }` silently bound everything instead of matching `Color.Red`, and was caught only by
the two partial safety nets of an unused-binding warning and an unreachable-arm error.

Swift's leading-dot inference (`.Red` meaning "the variant of whatever type is expected")
would have been the elegant symmetric answer and is unavailable:
[ADR-0053](0053-line-continuation.md) takes `.` at line start as the continuation token, so
`.Red` on its own line is a continuation.

Scoping resolution to enums explicitly named in this module plus the prelude is what keeps
[ADR-0052](0052-imports-name-their-binding.md)'s guarantee — every name traces to a visible
binding. [ADR-0093](0093-an-import-may-name-a-type.md) later allowed a type import to put
one foreign enum in that scope explicitly. Merely importing its module does not admit its
variants, so an upstream addition cannot silently change a downstream program.

On struct shorthand: [ADR-0017](0017-call-syntax-constructors.md) required labels so that a
reader sees which field gets which value. That argument survives shorthand intact, because
shorthand exists **only when the local's name already is the field's name** —
`User(id, name)` tells a reader exactly what `User(id: id, name: name)` does. So the
labels-required rule was buying nothing in precisely the case shorthand covers. Rust's
field-init shorthand is the same rule and is uncontroversial.

Requiring labels in patterns instead was refused: it makes the common destructure
noticeably worse for uniformity nobody was asking for.

## Revisit if

`ambiguous-variant` fires often in real code, which would mean variant names collide
routinely across enums in one module. The answer would be scoping resolution to the
expected type rather than to the module, not silently picking one.
