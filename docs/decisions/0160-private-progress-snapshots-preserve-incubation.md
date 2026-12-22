# ADR-0160: Private progress snapshots preserve incubation

- Status: accepted; source-and-evidence distribution only, no baseline declaration
- Date: 2026-10-11
- Amends: [ADR-0104](0104-unreleased-semantics-need-no-migration-epoch.md) and [ADR-0126](0126-stability-is-earned-in-stages.md), only their treatment of a private progress tag and its source-and-evidence snapshot as a possible compatibility baseline
- Reaffirms: [ADR-0148](0148-checks-run-in-tiers-and-rows-are-declared-in-batches.md), [ADR-0149](0149-a-row-starts-on-its-design-and-holds-on-its-evidence.md), and [ADR-0155](0155-milestone-evidence-follows-delivery-stages.md)

## Problem

The owner requested cleanup, consolidation onto `main`, and release of current progress
on 2026-10-11. M1 remains incomplete, and neither the Foundation baseline nor the public
preview has been declared. A private source snapshot can preserve that progress without
pretending to be a supported toolchain. ADR-0104's reference to a tag or published artifact
as a baseline creator needs a precise exception for this limited distribution.

## Program

The [progress record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/progress-release-2026-10-11.md) accompanies
`progress-2026-10-11`: consolidated Git source, retained qualification and an attached
manifest naming the final commit and asset digests. It distributes no supported
toolchain binary and introduces no language level or versioned acceptance contract.
The repository and release remain private.

## Decision

**A private progress snapshot of source and evidence does not create a compatibility
baseline.** This exception applies only when all of these conditions hold:

1. The repository and release retain their existing private access controls.
2. The release is a GitHub prerelease, excluded from the latest-release designation,
   and explicitly identifies itself as experimental, pre-baseline source and evidence.
3. The snapshot distributes no supported executable toolchain, declares no language
   level or versioned acceptance contract, and promises no compatibility between
   development commits. Existing examples remain source evidence at their named revision.
4. A retained manifest names the immutable source commit, archive hashes, actual
   qualification and known limitations. Historical runs retain their original source
   and execution identities; source applicability is explicit.
5. The owner authorizes publication, and independent review and applicable ordinary
   checks qualify the integrated source. Missing evidence and failed runs remain visible.

Use standard Git archive and GitHub prerelease publication for this snapshot. Its tag
is `progress-2026-10-11`, and its release sets `latest=false`. The workspace package
version remains a separate fact; the progress tag does not impersonate the existing
`v*` release workflow or a language milestone.

This permission changes no implementation prerequisite, row acceptance, owner batch
declaration or launch gate. M1 remains in progress. The Foundation baseline, supported
toolchain distribution, public repository opening, package publication and promoted
preview still require their existing declarations and evidence. The promoted release
workflow, including unattended qualification, candidate archive integrity and agent
rehearsal, remains unchanged.

## Rejected

- Call the snapshot a Foundation or public preview release: the relevant gates are open.
- Treat the GitHub prerelease flag as a compatibility promise: it describes this artifact's
  status and supplies no language-level evidence.
- Skip checks in the promoted release workflow: a source snapshot is a separate operation,
  not a weaker supported-toolchain gate.
- Add a release configuration system for one snapshot: Git archive, checksums, a manifest
  and the existing GitHub release operation provide the required mechanism.

## Interactions

- Source semantics and migration: no spelling, meaning or migration epoch changes.
  ADR-0104 and ADR-0126 continue to govern every actual compatibility baseline.
- Evidence: finite comparisons, logical counters, physical observations, historical
  timings and human studies retain their separate scopes.
- Distribution: repository visibility, crates.io publication, promoted website
  deployment and supported platforms remain unchanged.
- Milestones: a completed component or source snapshot does not declare a row or M1 held.

## Migration status

Pre-baseline project distribution only. The snapshot creates no supported language
level and no compatibility or migration obligation.

## Acceptance

The final manifest binds consolidated source, exact attached archive bytes, actual
check outcomes and retained evidence. Independent review confirms that release wording
preserves missing qualification, historical failures and private access. The published
tag resolves to the manifest's source commit, the release is a prerelease with
`latest=false`, and downloaded assets match the manifest. The owner verifies these
terminal facts; this decision does not claim they have already occurred.

## Rationale

A source-and-evidence snapshot lets collaborators recover the exact integrated work
and assess its recorded checks. Keeping it private and excluding supported binaries,
language levels and compatibility promises preserves incubation while qualification
continues. A separate tag and manifest identify that limited artifact without changing
the supported-toolchain workflow or any baseline requirement.

## Revisit if

The owner proposes public distribution, supported toolchain binaries, a language-level
promise or a versioned acceptance contract. Those operations require their existing
baseline and release decisions, or a new accepted decision before changing that boundary.

**Amended 2026-12-21 (Program, condition 1 and the publication form).** The `progress-2026-10-11` release is withdrawn: it is now an unpublished draft, so its archives and manifest are not distributed. The tag stays and becomes readable when the repository does ([ADR-0235](0235-the-repository-goes-public-when-a-checklist-holds-and-work-lands-on-main-continuously.md)). Private access was a condition for publishing the snapshot, not a promise that its source stays private. A readable tag still creates no compatibility baseline, distributes no toolchain and promises nothing between development commits.
