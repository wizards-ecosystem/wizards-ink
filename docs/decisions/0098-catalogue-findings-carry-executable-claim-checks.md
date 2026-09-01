# ADR-0098: Catalogue Findings Carry Executable Claim Checks

- Status: accepted
- Date: 2026-08-30
- Amends: [ADR-0068](0068-leetcode-evidence.md)

## Problem

The graded catalogue is decision evidence, but its schema checked only record shape and
solution behavior. A `meets` grade with different recorded bounds failed; a stale `misses`
grade or a finding about surface that had since shipped did not. After ADR-0089 through
ADR-0096 landed, records continued to claim that list extrema, in-place map-entry mutation,
and other available mechanisms were absent. The compiler could refute those claims, but the
gate never asked it to.

Natural-language findings also combined independent claims. One surviving diagnostic could
then hide that the other half had become false.

## Decision

**Every bucket-three finding carries at least one executable claim check.** Catalogue schema
2 defines two checks:

- `absent` selects a compiler-owned inventory entry by scope and name, with an optional
  exact signature. The finding remains current only while no selected entry exists.
- `rejects` is a complete Wizzy source probe and the exact set of error codes it must
  produce. A probe that starts compiling, or fails differently, forces the record to be
  reviewed.

All checks on a finding must hold. Independent premises are separate findings, so one cannot
mask another. The gate ignores warnings in rejection probes, but it accepts neither an empty
code set nor duplicate expected codes.

Complexity remains a structural review: a compiler run cannot prove an asymptotic bound.
Its finding must still expose at least one executable premise, such as the rejected mutation
or access form that forces the worse algorithm. Measurements remain required when the
premise is performance rather than expressibility.

## Rationale

The inventory and checker are already the authorities for what can be written. Reusing them
makes a finding fail at the same change that invalidates it, instead of depending on a later
reader recognizing stale prose. Exact diagnostic sets keep a malformed probe from surviving
on an unrelated error.

A vocabulary of feature flags was rejected: it would duplicate the inventory and syntax
rules, then become the next stale catalogue. Searching solution text was rejected because a
spelling is not a resolved language mechanism. Automatically inferring asymptotic bounds was
rejected because running examples cannot establish them.

## Revisit if

A finding's premise is neither an inventory absence nor a rejected program. Add another
compiler-owned check kind only with a concrete catalogue record that cannot be made
falsifiable by these two.
