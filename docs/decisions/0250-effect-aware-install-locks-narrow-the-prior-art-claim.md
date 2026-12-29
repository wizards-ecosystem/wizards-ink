# ADR-0250: Effect-aware install locks narrow the prior-art claim

- Status: accepted
- Date: 2026-12-28
- Amends: [ADR-0034](0034-effect-versioning.md) and
  [ADR-0193](0193-interface-queries-carry-every-public-clause.md) (prior-art claims only)

## Problem

ADR-0034 reports what its August 2026 search found. ADR-0193 repeats that search as a
claim that no tool includes effects. [Fighting Supply Chain Attacks with Effect Systems,
OOPSLA 2026](https://2026.splashcon.org/details/oopsla-2026/120/Fighting-Supply-Chain-Attacks-with-Effect-Systems)
described an effect-aware Flix package manager that enforces effect-safe upgrades
with effect lock files. Published after the August search, that result was already
available when ADR-0193 repeated the absence claim. ADR-0190 cites it for install policy.

## Program

[The publish check](../../crates/wzi/tests/packages.rs) exercises a dependency that
widens its declared authority without increasing the major version.

## Decision

The August search remains a dated research observation, not a present absence claim.
Flix is prior art for effect-aware package upgrades and install-time effect locks.
Wizzy's publish-time check compares public authority clauses to the requested semantic
version, and its install diff reports authority and other facts under project policy.
Neither decision requires a first-mover claim. The rules of ADR-0034, ADR-0193 and
ADR-0190 stand.

## Rejected

- Keeping an undated absence claim would overlook the published Flix work.
- Removing the August observation would erase the basis for the earlier decision.

## Interactions

This correction affects the explanation of effects, authority and package tooling.
Memory, concurrency, native and component boundaries, and self-hosting are unchanged.

## Migration status

No language or package format changes. Pinned projects keep their existing lock files.

## Acceptance

`a_mislabelled_version_is_refused_at_publish` exercises the unchanged publish rule.

## Rationale

A release author chooses a version. An installer chooses whether to trust an upgrade.
The two checks serve different readers.

## Revisit if

A published tool compares public effect ceilings with a proposed semantic version.
Include that comparison in the rationale for the publish rule.
