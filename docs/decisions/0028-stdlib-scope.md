# ADR-0028: A Large Standard Library Over a Small Trusted Core

- Status: accepted; import spelling amended by
  [ADR-0052](0052-imports-name-their-binding.md)
- Amended by: [ADR-0139](0139-secrets-are-minted-under-their-own-effect.md) (`std.secrets`
  joins the minting core)
- Amended by: [ADR-0184](0184-a-capability-is-a-value-its-minting-module-narrows.md) (`fs.File` names the file resource), [ADR-0186](0186-a-child-process-runs-with-host-authority-and-the-launch-says-so.md) (`std.process` owns the `process` effect)
- Date: 2026-08-24

## Problem

The standard library is load-bearing in decided designs — effectful primitives are the
only things that mint capabilities ([design/authority.md](../design/authority.md)), and
the corpus implies collections, strings and files — but nothing decided its scope, its
inclusion bar, or its compatibility policy.

The usual framing is convenience: batteries-included wins adoption (Go's `net/http`),
minimal keeps the surface honest. Wizzy has a second thing riding on it. `print` may
touch the world because `std.io` says so, and **no other code in the language can grant
that power** — user code can only pass along authority it was handed. So the standard
library is the one piece of code that is *trusted* rather than *checked*, and its size
is a security property.

Read naively those two pull in opposite directions. They do not.

## Decision

**Wizzy ships a large standard library, and only a small part of it can mint
capabilities. Everything is `import std.x as x` with no dependency ceremony; the distinction is
internal.**

- **The minting core** — `std.fs`, `std.env`, `std.io`, `std.time`, `std.random`,
  `std.net`, `std.process` — is the trusted computing base. It is the only code that
  turns a primitive into authority, it is small enough to read in an afternoon, and it
  is audited as such. Nothing is added to it that does not genuinely need to mint.
- **Everything else is ordinary Wizzy**, checked exactly like user code: `std.json`,
  `std.http`, `std.regex`, `std.time.Date`, `std.crypto`, `std.url`, `std.text`,
  `std.math`, `std.collections`. `std.http` gets its socket access handed to it the way
  your program would; the compiler proves its effects rather than trusting them.
- **A user never sees the trust line.** `import std.http as http` works with no dependency to declare
  and no version to pick. The core/ring split shows up in exactly one place:
  `wzi capabilities` says which effects are *minted* and which are *forwarded*, and only
  the minting core appears in the first list.
- **The inclusion bar** is: a thing most applications need, that is hard to get right
  once, and that is stable enough to promise forever. Regular expressions, dates, HTTP,
  crypto primitives, and JSON all pass. A GUI toolkit does not — not because it is large
  but because it is not stable enough to promise forever.
- **Versioning:** the minting core versions with the language and breaks only with a
  major. The outer ring versions with the toolchain and may deprecate on a minor, with
  the deprecation carried as a machine-applicable fix-it so `wzi fix` performs the
  migration.

## Why this rather than either extreme

- **A small library makes interop the only path, and interop is deliberately narrow.**
  [ADR-0026](0026-interop-components.md) makes every foreign call a component boundary,
  which is right for a database driver and absurd for parsing a date. The library has to
  carry what does not deserve a sandbox.
- **A large *trusted* library is the real cost, and it is avoidable.** Go's standard
  library is one trust domain because Go has no way to say otherwise. Wizzy does: the
  effect system means `std.http` needs no privilege to exist, only a socket to be handed
  one. The security property people reach for minimalism to get is available without the
  minimalism.
- **It keeps the manifest honest.** Because the ring is checked and not trusted, an
  effect appearing in a program's manifest through `std.http` has a proof behind it, the
  same as one through user code.

## Consequences

- **The minting core is the audit surface named in the authority model.** A change to it
  is a change to the trusted computing base and is reviewed as one; a change to the ring
  is ordinary code review.
- **First-parameter overloading is required** ([ADR-0037](0037-surface-forks.md) §2),
  because `std.fs` will declare both a `FileHandle` and a `Dir` and each needs its own
  `close`. A library this size cannot live under one-resource-per-module.
- **The ring is the corpus's biggest consumer.** Every ring module is a Wizzy program
  held to the same gates as `examples/` — it checks clean, formats canonically, and
  carries clauses `wzi fix` would not rewrite.
- **Determinism is a spec requirement of the whole library, not a property of the core**
  ([ADR-0030](0030-deterministic-simulation.md)): seeded hashing, insertion-ordered
  iteration, no address leakage. A ring module that broke it would break simulation
  testing for every program that imports it.
- **Overriding**: a user function whose first parameter fits beats a ring function of the
  same name, by ordinary first-parameter resolution. That is the escape hatch for every
  place the library guessed wrong, including [ADR-0027](0027-serialization.md)'s
  `to_json`.

## Revisit if

The ring grows something that cannot be written without minting — a facility that needs
a primitive the core does not expose. That is evidence the core is drawn in the wrong
place, and the response is to move the line deliberately rather than to widen the ring's
privileges.

**Amended 2026-09-06.** [ADR-0139](0139-secrets-are-minted-under-their-own-effect.md) adds
`std.secrets` to the minting core, under its own effect `secrets`, because a secret must
come from the host and cannot be written in ordinary Wizzy. `std.crypto` stays in the ring
exactly as listed above; the only pieces a machine must promise, fixed-time comparison and
zeroing, live in `std.secrets`.

**Amended 2026-11-09.** [ADR-0184](0184-a-capability-is-a-value-its-minting-module-narrows.md) names the file resource `fs.File`; `FileHandle` above illustrated why first-parameter overloading is required and is not the type's name. [ADR-0186](0186-a-child-process-runs-with-host-authority-and-the-launch-says-so.md) makes `std.process` the module that owns the top-level effect `process`.
