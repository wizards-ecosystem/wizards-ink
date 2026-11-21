# ADR-0221: A variant never takes a built-in call

- Status: accepted
- Date: 2026-11-21
- Extends: [ADR-0093](0093-an-import-may-name-a-type.md) (a new import never makes a different
  program), [ADR-0203](0203-eight-corrections-close-the-m2-audit.md) item 6 (`reserved-type-name`)

## Problem

The first lexer written in Wizzy declared `enum TokenKind { Int ... Float ... }`. Every module that
imported `TokenKind` then read `Int(bytes[at])` as the variant, not the conversion, and the program
failed far from the cause with `variant-arity`. A program with no such error would simply have
built the wrong value. Nothing said why.

The checker resolves a bare call name in this order: locals; this module's functions and constants;
module bindings; bare variants, from this module's enums, from enums imported by name and from the
prelude's `Option`, `Result` and `Desc`; the prelude's builtins; the prelude's functions; types. A
prelude variant that meets a local one, as a user `Some` does, is already `ambiguous-variant` at the
use, and `Option.Some` names the one meant. A builtin comes after the variants, so a variant named
`Int`, `Float`, a sized number, `List`, `Map`, `Set`, `Deque`, `Heap` or `Bytes` hid it without a
word, in its own module and in every importer. That breaks ADR-0093's promise that a new import can
turn a bare use into an error but never into a different program, and it is the shadowing
`reserved-type-name` exists to stop for type names.

## Decision

**A variant whose name is a built-in conversion or constructor is `reserved-variant-name` where it
is declared**, and the message names both: ``variant `TokenKind.Int` would take `Int(...)` from the
built-in `Int` ``. Such a variant is never a bare candidate, so `Int(x)` stays the conversion
everywhere and the error is reported once, at its cause.

The refusal is at the declaration, not an ambiguity at the use, because a builtin has no qualified
spelling: an ambiguity there could only be resolved by losing the conversion in that module. There
is no machine-applicable fix, because the new name is the author's choice. A type name that has no
built-in call stays open to variants, as in `json.Value.Bool`.

## Rejected

- **A warning that allows the shadow.** The program would still mean something different in every
  importer, which is the surprise the rule exists to end.
- **Refusing every built-in type name as a variant.** `Bool`, `String` and the rest have no call to
  take, and refusing them would rename `json.Value.Bool` for no reader's benefit.
