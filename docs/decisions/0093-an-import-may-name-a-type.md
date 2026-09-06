# ADR-0093: An Import May Name a Type

- Status: accepted
- Date: 2026-08-29
- Amends: [ADR-0052](0052-imports-name-their-binding.md), [ADR-0050](0050-construction-and-patterns.md),
  [ADR-0055](0055-naming-is-checked.md)

## Problem

[ADR-0050](0050-construction-and-patterns.md) makes a bare uppercase name resolve against
"the enums declared in this module, plus the prelude", and imported enums always qualify.
The qualified form is three levels deep, because the module binding, the type, and the
variant are all named:

```wzi
match token.kind {
    lexer.TokenKind.Plus => ...
    lexer.TokenKind.Minus => ...
}
```

In an application that is a corner case. In a compiler, cross-module enum matching is the
main text: the [self-hosting rehearsal](../research/archive/pre-bootstrap-readiness-2026-08-29.md)
recorded a single match arm running to 89 columns of which 60 were qualification. There is
no selective import and no per-type alias, so nothing shortens it.

The reason imported variants are not bare is worth keeping. Bare-ness is a **scope**
question, and [ADR-0050](0050-construction-and-patterns.md) bounds the scope so that "a
declaration elsewhere can turn code into a compile error, never into a different program".
[ADR-0076](0076-nullary-variants-are-values-not-calls.md) went further and refused
expected-type resolution outright: two variants sharing a bare name are ambiguous
"regardless of expected type". So the shortening cannot come from making resolution
type-directed. It has to come from scope.

## Decision

**An import path may name a `pub` type inside a module, and the binding brings that type
into scope exactly as a local declaration would.**

```wzi
import lexer as lexer
import lexer.TokenKind as TokenKind

let t = TokenKind.Plus
match token.kind {
    Plus => ...
    Minus => ...
}
```

- The path is `import <module>.<Type> as <Binding>` and
  `import std.<module>.<Type> as <Binding>`. Only a `pub` type crosses.
- The binding is a type name in this module: `TokenKind.Plus` names its variants and
  `TokenKind` is writable wherever a type is.
- **An imported enum's variants are bare candidates, exactly as a local enum's are.**
  Every rule around them is unchanged: two in-scope enums sharing a variant name is
  `error[ambiguous-variant]` resolved by qualifying, an opaque type's variants stay
  unconstructible outside their module, and a new import can turn a bare use into an error
  but never into a different program.
- The module form is untouched. `lexer.TokenKind.Plus` still works, and a module import is
  still required to reach a module's functions.

**Case is grammar here too.** [ADR-0055](0055-naming-is-checked.md) makes modules
`snake_case` and types `UpperCamelCase`, so the last path segment already says which kind
of thing is being imported, and the binding takes that segment's class:

```wzi
import lexer as lexer                   // snake path segment, snake binding
import lexer.TokenKind as TokenKind     // UpperCamel segment, UpperCamel binding
import lexer.TokenKind as tok           // error: naming
```

## Rationale

The decision is *which mechanism shortens the name*, and there were three candidates.

**Type-directed bare variants** — a bare variant resolves against whatever type the
context expects — is the shortest at the use site and is what Swift's leading-dot form
buys. It was refused twice over. It contradicts
[ADR-0076](0076-nullary-variants-are-values-not-calls.md) directly, which decided that
expected type never disambiguates a variant, on the ground that adding a second enum must
not silently change a program. And it would make bare-ness mean two different things: scope
for a local enum, type for an imported one. Swift's spelling is unavailable anyway, since a
leading `.` at the start of a line is already
[ADR-0053](0053-line-continuation.md)'s continuation marker.

**A shorter qualified form**, letting `lexer.Plus` reach the variant without naming the
enum, was refused because two enums in one module may share a variant name and the module
prefix cannot tell them apart. It would create an ambiguity that the current three-level
form does not have.

**Naming the type in an import** is the remaining answer, and it is the one that adds no
mechanism at all: bare-ness stays a scope question, the scope is still a list of enums this
module can see, and an import is still the one thing that puts a foreign name in scope.
Rust reaches the same place with `use`, OCaml with `open`, Koka with a local alias. The cost
is one line per type, which is the line that says where the name came from, and which
[ADR-0052](0052-imports-name-their-binding.md) already decided is worth writing.

Extending it to structs as well as enums was not a separate decision: an import names a
`pub` type, and refusing half the types would be a rule with no reason behind it. A struct
import removes the same qualification noise from construction and patterns.

## Revisit if

Programs import many types from one module and the import block becomes the noise the
qualification used to be. The answer is a grouped form naming each binding —
`import lexer.{TokenKind as TokenKind, Token as Token}` — never a wildcard, because a
wildcard is the one spelling that stops saying where a name came from.
