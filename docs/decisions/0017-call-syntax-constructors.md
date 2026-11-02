# ADR-0017: Call-Syntax Constructors

- Status: accepted (amends ADR-0014's grammar and spec/03's construction syntax)
- Date: 2026-08-23
- Amended by: [ADR-0079](0079-one-explicit-type-application.md) (direct constructor
  interface versus positional structural function values)

## Problem
The research pass ([research/syntax-tooling.md](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/syntax-tooling.md)) found a
real grammar defect the spec was silent on: with brace construction
(`Point { x: 1, y: 2 }`), `if p { }` is ambiguous — is `{ }` the if-body or a struct
literal completing the condition? Every brace-syntax language must resolve this (Rust
bans struct literals in condition positions via a parser restriction; Swift uses call
syntax and never has the problem).

## Decision
Struct construction is **labeled call syntax**: `Point(x: 1.0, y: 2.0)`,
`User(id: 7, name: "Ada")`. Labels are required and must match field names (constructors
are the one place v0.1 has labeled arguments; general named arguments remain a future
question). Braces keep exactly one meaning — blocks. Constructors are ordinary functions:
they can be passed first-class (`xs.map(Wrap)`) and compose with generic inference.
Struct *declarations* keep braces (`struct Point { x: Float ... }`). Struct **patterns**
mirror construction: `User(name, age: a, ..)` — inside a struct pattern a bare
identifier is shorthand for `field: field`; `..` ignores remaining fields. Enum variant
payloads remain positional in both construction and patterns.

## Rationale
Chosen by the language owner over Rust-style brace literals + condition-position
restriction. The ambiguity never exists anywhere (no restriction machinery to teach),
one brace meaning aids humans, tools, and error recovery, and
constructors-as-first-class structural function values is the more composable model
(Swift-proven). ADR-0079 later makes explicit that labels and shorthand belong to a direct
constructor call; a value of `fn(...) -> T` has the positional interface that type states.

## Revisit if
Not expected; this closes a grammar hole permanently.
