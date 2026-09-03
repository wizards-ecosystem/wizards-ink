# ADR-0081: Opaque Types Seal Construction

- Status: accepted
- Date: 2026-08-27
- Amends: [ADR-0015](0015-object-model.md),
  [ADR-0024](0024-derived-traits.md), and
  [ADR-0039](0039-ambient-boundary.md)
- Amended by: [ADR-0118](0118-unreleased-migrations-close-with-their-spelling.md)
  (the identifier migration clause)

## Problem

The capability design requires an unforgeable value: code can use authority it receives
but cannot construct authority from ordinary data. The current module model cannot express
that. A private type may not appear in a public signature, while a `pub struct` exports its
constructor and every field. Calling a compiler-only `Caps` struct private would be a
one-off exception at the security boundary.

The same abstraction is needed independently for parser handles, validated tokens,
component resources, and public APIs whose representation must change without breaking
callers. A module boundary that hides functions but cannot hide representation is not a
complete module boundary.

## Decision

**`opaque` is the general representation-sealing modifier for nominal types.**

```wzi no-parse
pub opaque struct ReadCap {
    root: String
}

pub fn read(cap: ReadCap, path: String) -> Result<String, Error> uses fs.read {
    ...
}
```

It is valid on `struct`, `enum`, and `resource` declarations, after an optional `pub`.
Inside the defining module, the declaration behaves like its transparent counterpart.
Outside that module:

- the type name and any public functions using it are visible;
- its fields, variants, constructor values, construction shorthand, and structural
  patterns are not visible;
- values may be bound, passed, returned, stored where their mode permits, and supplied to
  public operations from the defining module;
- diagnostics say that construction or representation is sealed and point to the public
  operations that return the type.

Each declaration is nominal and generative: two opaque declarations with identical hidden
representations are different types. `pub opaque` is therefore allowed in public
signatures and does not expose its hidden field or payload types. A non-`pub` opaque type
remains module-private as before.

An opaque type derives none of `Show`, `Eq`, `Ord`, `Hash`, or `Data` structurally across
the boundary. Its defining module may expose named operations that perform those jobs;
future user-defined conformance can make a public semantic promise deliberately. Ordinary
copyability remains unless the declaration is `resource`. Opaque runtime/capability
identities are not `Data` and therefore cannot be installed behind a channel, task, or
future `Shared` identity.

`opaque` becomes a claimed-and-spent language word. Existing use as an identifier receives
the naming migration path required by ADR-0063; it is not reinterpreted silently.

## Rationale

Private constructors without private fields still expose representation through reads;
private fields without private constructors permit forged values. One modifier seals both
and gives every consumer the same abstraction boundary. It also avoids adding
capability-specific syntax or a second nominal-type family.

Defaulting opaque types to no structural operation traits prevents private fields from
silently becoming public equality, ordering, hashing, serialization, or display contracts.
Capability values remain freely copyable as ADR-0018 requires; unforgeability comes from
construction authority, not linearity.

## Revisit if

A public opaque data value needs a derived operation often enough that named module
functions are material boilerplate. The answer belongs to the coherent user-conformance
mechanism when it is admitted, not an exception that peers through sealed fields.
