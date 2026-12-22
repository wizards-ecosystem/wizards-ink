# ADR-0235: The repository goes public when a checklist holds, and work lands on main continuously

- Status: accepted
- Date: 2026-12-07
- Amends: [ADR-0126](0126-stability-is-earned-in-stages.md) (repository visibility no longer waits for Gate 2
  or travels with the first promoted release), [ADR-0150](0150-work-reaches-main-daily-by-reviewed-pull-request.md)
  (work reaches `main` continuously, not once a day by pull request),
  [GOVERNANCE.md](../../GOVERNANCE.md) (who changes visibility)
- Reaffirms: [ADR-0174](0174-evidence-lives-outside-the-tree-and-a-declaration-is-a-page-plus-a-tag.md) (history is
  not rewritten), [ADR-0218](0218-the-integrator-holds-a-milestone-on-retained-evidence-and-fresh-agents-stand-in-for-outside-readers.md)
  (the integrator holds what the owner would otherwise declare)

## Problem

ADR-0126 says the repository opens at Gate 2 together with the first promoted release, "so there is no dead public
repository phase", and GOVERNANCE.md reserves visibility to the owner. The owner decided on 2026-12-07 that the
repository, the releases, the packages and the site go public on the integrator's judgment once a source-coherence
check passes. The records still said the opposite, so README, STATUS, CONTRIBUTING, the site and the launch pages
each carried a sentence that the repository is private or that publication waits on Gate 2, and each would be false
on the day the repository opens. Separately, CONTRIBUTING and ADR-0150 describe a daily merge of reviewed pull
requests; the last such merge was on 2026-10-10, and every lane since lands on `main` as it finishes.

## Program

[STATUS.md](../../STATUS.md), [README.md](../../README.md), [CONTRIBUTING.md](../../CONTRIBUTING.md) and
[docs/launch/readiness.md](../launch/readiness.md) are the programs: before this record each stated a condition
for visibility that the owner had withdrawn.

## Decision

**The repository, its releases, its packages and the site become public when the integrator finds the checklist
below true at the commit that is published; nothing else gates visibility.**

1. No secret and no personal data in the tree: no credential, no account identifier, no address, no host or
   home-directory name beyond the named reference machine.
2. Licences and notices complete: the dual licence, every third-party licence the tree or a release archive
   carries, and the trademark notice.
3. First-contact files present: README, CONTRIBUTING, SECURITY with a route a stranger can use, SUPPORT, the code
   of conduct and the issue and pull-request templates.
4. Every claim in README, STATUS and the site is true at that commit, and no sentence says the repository is private
   or that publication waits on a gate.
5. A pull request never runs on the self-hosted runner.

History goes out as it is, with its author address, its evidence tags and their paths, unless the owner says
otherwise; rewriting it would change every declared revision (ADR-0174). The integrator holds the checklist as it
holds a milestone: on retained evidence, with a fresh agent's read of the claims. Gate 2 keeps its checklist as the
description of what the first promoted preview release contains and claims; it no longer holds visibility. The line
of ADR-0126 that no issue tracker exists until the repository is published now ends when the repository is public.

**Work lands on `main` continuously.** A lane commits on its own branch in its own worktree and the integrator
merges it onto `main` when its lane checks pass. `python scripts/verify.py land` runs once per batch, `changed`
runs the deep checks the change touched, and `night` runs unattended; builds and tests do not run at every merge. An
outside contributor opens a pull request, which the integrator reviews and merges the same way.

## Rejected

- **Visibility at Gate 2, with the first release.** Nothing in Gate 2's checklist protects a stranger who reads the
  repository: the checklist above is what a stranger meets, and an honest status page already says there is no
  release. Waiting only delays outside review of the source, which the project has no other route to.
- **Rewriting history first.** It removes the author address and the paths in the evidence tags, and breaks every
  declaration's bound revision and about 170 permalinks; ADR-0174 already refused it.
- **An owner declaration for the flip.** ADR-0218 found that a declaration is worth its evidence bar, not its
  signature; the checklist is the bar.
- **A daily reviewed-pull-request merge for all work.** It made every dependent lane wait a day for work that had already passed its checks, and it
  was not kept.

## Interactions

- **Memory, effects, authority, concurrency, native and component boundaries:** none.
- **Tooling:** the self-hosted runner serves pushes to `main` and nightly runs only; a pull request runs on
  GitHub-hosted runners.
- **Self-hosting:** none. The fixed point stays an input to Gate 2, not to visibility.
- **Claims:** [docs/launch/claims.md](../launch/claims.md) still limits every public sentence to retained evidence.

## Migration status

Greenfield incubation under ADR-0126. No pinned project exists.

## Acceptance

The integrator runs the checklist at the commit it publishes and retains the result with the tag of that commit.
The process half of this record is kept by review at each landing.

## Rationale

A public repository with an honest status page costs nothing the project is protecting, and a private one costs
outside eyes on the compiler, the specification and the claims. The staged stability promises of ADR-0126 are
unchanged: they bind what a release promises, and no release exists. Prior art: Rust, Go and Zig developed in the
open from their first commits, with explicit experimental status and no compatibility promise.

## Revisit if

- A secret or personal datum is found in the published tree or its tags: rotate it and reopen the history question.
- A stranger's pull request reaches a self-hosted runner.
- A claim in README or on the site is found false at the published commit.

**Amended 2026-12-21 (item 5 and the Tooling line).** No self-hosted runner is registered: the last one went
offline on 2026-12-14, and every workflow job now runs on GitHub's standard runners, which are free for a
public repository and skipped in a private one. Item 5 reads: a pull request runs only on GitHub's own
runners, with a read-only token and no secret. The danger it guarded against, a stranger's code on a machine
the project owns, cannot arise without one, and adding such a runner reopens this item.
