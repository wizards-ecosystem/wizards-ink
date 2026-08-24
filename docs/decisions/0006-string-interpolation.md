# ADR-0006: Always-On `{}` Interpolation + Tagged Strings

- Status: accepted
- Date: 2026-08-23

## Problem
The draft used `"...{ticket}"` in examples without ever specifying interpolation — no
syntax, no escaping, no display protocol.

## Decision
**All string power flows through `{}`.** Every double-quoted string interpolates
`{expr}` (with format specs `{x:.2}` etc.); `{{`/`}}` escape literal braces; compiled to
direct formatting calls (no runtime template parsing). Tag prefixes (`sql"..."`,
`html"..."`, v0.2+) hand text-parts and hole values *separately* to an ordinary library
function — parameterized SQL and escaped HTML by construction.

## Rationale
One mechanism, three wins: simplicity (no `f` prefix to forget — Python's classic silent
bug), speed (compile-time desugaring), power (the Python t-string / JS tagged-template
synthesis makes injection bugs unwritable). Directed by the language owner: `{}` is *the*
string mechanism.

## Revisit if
Tag-protocol design (v0.2) reveals the `StringTemplate` type needs variadic generics the
type system doesn't want — fallback is a fixed-arity family, not new syntax.
