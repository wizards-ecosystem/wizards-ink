# ADR-0052: Every Import Names Its Binding

- Status: accepted
- Date: 2026-08-25
- Amends: [ADR-0028](0028-stdlib-scope.md)
- Amended by: [ADR-0093](0093-an-import-may-name-a-type.md),
  [ADR-0118](0118-unreleased-migrations-close-with-their-spelling.md) (an invalid
  import gains no binding), [ADR-0119](0119-a-rejected-import-is-a-mark.md) (it answers
  queries anyway)
- Superseded in part by: [ADR-0136](0136-six-ergonomic-changes-close-the-syntax-faucet.md) (the mandatory alias: `as` stays for renames and is no
  longer required)

## Problem

[09 — Modules](../spec/09-modules.md) states: "no glob imports, no renaming in v0.1."
`import std.io` binds the last path segment, `io`.

Two dependencies whose last segments collide cannot both be imported, and there is no
workaround. This expires at v0.3 packages rather than v0.4 self-hosting: third-party code
is when collisions stop being hypothetical.

A second, quieter cost is the implicit rule itself. To know what name a file gained, a
reader has to know the shape of a path they may not recognise.

## Decision

**An import states the name it binds. The `as` clause is mandatory.**

```wzi
import std.io as io
import net.io as net_io
import std.fs as fs
```

- A bare `import std.io` is an error carrying a machine-applicable fix that adds `as io`.
- The bound name follows [ADR-0055](0055-naming-is-checked.md): `snake_case`.
- **No glob imports.** No `import std.io.*`.
- **No selective binding.** No `import std.io.{read_line}`.

## Rationale

Mandatory `as` is stronger than optional aliasing and simpler. It deletes the implicit
last-segment rule rather than adding an exception to it: every name in a file traces to a
visible binding, collisions cannot be created by accident, and there is no case where
knowing what a file imported requires knowing a path's shape.

The redundancy in `import std.io as io` is the price, and it is the same price
[ADR-0002](0002-let-var-bindings.md) already pays for always writing `let` — a keyword that
is redundant in the common case and removes a rule in every case.

Glob was refused. Rust ships it and its own style guide discourages it; Go forbids it; Java
has it and IDEs exist partly to undo it. Wizzy needs it less than any of them, because UFCS
already means `text.trim()` works without importing `trim`.

Selective binding was refused for the same reason it is tempting: it shortens hot call
sites by making a bare name's origin invisible at the point of use.

`as` was free to spend. It is not reserved today, and
[ADR-0021](0021-calls-and-constants.md) already made conversions call-syntax (`Int(x)`,
`Float(x)`), so `as` will never be needed for casts. It carries one meaning in both places
it now appears — here, and in the component boundary's external-name clause
([ADR-0055](0055-naming-is-checked.md)) — namely *bind this under that name*.

This also keeps [ADR-0050](0050-construction-and-patterns.md)'s scope rule coherent: bare
variant names come from this module's enums and the prelude, never from an import, so an
imported module contributes exactly one name and it is the one written after `as`.

## Revisit if

A module is imported so often, and used so heavily, that qualification becomes the dominant
noise in a file. The answer would be selective binding with an explicit list, never a glob,
and it would have to explain how a reader traces a bare name back to its module.
