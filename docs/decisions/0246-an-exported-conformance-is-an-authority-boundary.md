# ADR-0246: An exported conformance is an authority boundary

- Status: accepted
- Date: 2026-12-28
- Amends: [ADR-0039](0039-ambient-boundary.md) and
  [ADR-0194](0194-ambient-is-checked-where-a-package-boundary-is.md) (their `pub` boundary
  includes a conformance implementation callable through an exported type and interface)
- Reaffirms: [ADR-0133](0133-an-interface-is-conformed-to-explicitly.md) (a conformance holds
  wherever its type and interface can be named)

## Problem

A dependency can export a type and an interface whose conformance implements a requirement.
The implementation function is not written `pub`, but a caller in another package reaches it
through an interface bound. The ambient boundary check and authority manifest selected only
functions written `pub`. They omitted the implementation even when it reached the host through
an ambient operation, so the dependency's lock did not record that authority.

## Program

The package check in [packages.rs](../../crates/wizc/tests/packages.rs) calls an exported conformance through a
bound. The dependency implementation uses `fs.exists`. One version declares `ambient` and
installs with that effect in its lock. The same implementation without the declaration is
refused at the package boundary.

## Decision

A conformance implementation is an exported callable when both its interface and its
conforming type are public. Built-in types are public for this purpose. Such an implementation
has a canonical public effect ceiling and is subject to `ambient-across-boundary` in a
dependency. It appears in the package authority manifest and the install lock. An implementation
whose type or interface is private stays private. Compiler-derived implementations are excluded.

The requirement's ceiling still bounds every implementation. Declaring `ambient` on an
implementation therefore also requires the requirement to admit it. This uses the existing
effect and conformance checks, with no second authority rule for interface dispatch.

## Rejected

- Looking only for `pub fn` loses authority whenever dispatch goes through a requirement.
- Exporting every implementation would impose a public contract on private helpers.

## Interactions

Effects, authority and tooling use the same visibility rule in stage 0 and the self-hosted
compiler. The lock records ambient actions available through dispatch. Memory, concurrency,
native code and component boundaries are unchanged.

## Migration status

Before the Foundation Baseline, a dependency whose exported implementation uses ambient
authority must name it or accept a capability. Its consumer then reviews the lock change.

## Acceptance

[`an_exported_conformance_declares_ambient_authority_in_the_lock`](../../crates/wizc/tests/packages.rs)
checks the refusal and the declared dependency's lock.

## Rationale

A requirement call can exercise the implementation's authority without spelling its name.
Callers need that information when they decide whether to install the dependency.

## Revisit if

Conformance visibility changes so that an implementation can be called from another package
without both names being public. The authority boundary must then follow the new callability
rule.
