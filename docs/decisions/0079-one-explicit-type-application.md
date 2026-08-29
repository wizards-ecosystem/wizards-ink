# ADR-0079: One Explicit Type-Application Call

- Status: accepted
- Date: 2026-08-27
- Supersedes: [ADR-0065](0065-type-syntax.md) decision 3's collection-only value
  application and the “no `f<T>()`” clause
- Amends: [ADR-0017](0017-call-syntax-constructors.md),
  [ADR-0021](0021-calls-and-constants.md), and
  [ADR-0050](0050-construction-and-patterns.md)

## Problem

`List<T>()`, `Map<K, V>()`, `Set<T>()`, and `Deque<T>()` are the only expressions allowed
to apply type arguments. The parser and checker recognize all four directly while generic
functions and user constructors have no equivalent escape when inference is insufficient.
Adding another generic collection would require a fifth exception.

Constructor values expose a second mismatch. A direct struct call requires labels and
supports field shorthand, but `fn(A, B) -> S` contains neither labels nor shorthand. If
`let make = S` silently retained a hidden interface, two values with the same function
type would accept different calls. If it silently lost nothing, the function type would
be lying about what may be called.

## Decision

**1. Explicit type application is one call form:**
`callee<T1, ..., Tn>(arguments...)`.

- It applies to a generic function, struct constructor, payload-variant constructor, or
  compiler-provided generic callable under the same arity, bound, argument, and result
  inference rules as an inferred call.
- All declared type arguments are supplied or none are; `_` is not a type-argument
  placeholder.
- A non-generic callee or the wrong number of type arguments is an error at the type
  argument list.
- Type application without the following call is not an expression. Wizzy does not have
  partially specialized function values.
- Parsing is independent of whitespace. After an expression that can be a callee, `<` is
  type application only when a syntactically valid, balanced type-argument list closes
  with `>` and is followed by `(`. Otherwise `<` is comparison. Recovery never guesses
  from spaces.

The four empty collection constructors become ordinary zero-argument generic callables.
They retain the same source spelling and zero-argument rule, but no collection name is
recognized by the expression grammar. `Heap<T>()`, if evidence later admits `Heap`, needs
no syntax or checker exception.

**2. Direct declarations and structural function values have distinct, explicit call
interfaces.**

A call whose callee resolves directly to a named function or constructor uses that
declaration's labels, defaults, generic parameters, and constructor shorthand. A call
through a value of structural type `fn(A, B) -> R` is positional, has exact arity, and has
only the type information written in that function type. Labels, defaults, generic
parameters, and shorthand are not hidden runtime properties.

Thus a struct constructor remains first-class, but storing it performs the same
structural-function conversion as storing a named function:

```wzi no-parse
let user = User(id: 1, name: "Ada")
let make: fn(Int, String) -> User = User
let other = make(2, "Lin")
```

`User(id, name)` shorthand exists only on the direct constructor call. `make(id, name)`
is an ordinary positional value call. Likewise, storing a function with defaults yields
the full-arity structural function declared by its type; defaults remain available on a
direct resolved call.

## Rationale

General type application removes four grammar/checker privileges and gives generic code
the escape hatch collection construction already demonstrated it needs. Requiring the
following `(` gives the parser a grammatical delimiter without whitespace sensitivity and
does not spend another token.

Labels and defaults cannot be erased from the type while secretly remaining part of value
substitutability. Putting them into structural function types would make parameter names
type identity and would make the existing `fn(A) -> B` syntax incomplete. The chosen
boundary keeps direct calls readable and structural values genuinely structural. Passing
a constructor is an explicit choice to use it through that positional interface.

## Revisit if

Real higher-order APIs need to preserve labels or defaults through storage often enough
that positional structural calls become unclear. The replacement must put the interface
in the function type and define variance, equality, inference, and compatibility for it;
hidden per-value call rules remain disallowed.
