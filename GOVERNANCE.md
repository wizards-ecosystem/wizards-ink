# Governance

Before 1.0, the language owner decides language design, roadmap scope, releases, and the
public compatibility baselines releases create. From M3 on, the integrator holds milestones
and gates, the internal Foundation Baseline among them, on retained evidence
([ADR-0218](docs/decisions/0218-the-integrator-holds-a-milestone-on-retained-evidence-and-fresh-agents-stand-in-for-outside-readers.md)).
Acceptance depends on evidence and the recorded design, not a vote.

This policy implements [ADR-0125](docs/decisions/0125-wizzy-is-frontier-first-human-first-and-evidence-bound.md)
and the staged stability of
[ADR-0126](docs/decisions/0126-stability-is-earned-in-stages.md). The contribution mechanics
live in [CONTRIBUTING.md](CONTRIBUTING.md).

## Proposals

A design proposal starts with an accepted program and the feature-subtraction rubric in
[docs/vision.md](docs/vision.md#feature-subtraction-rubric). It identifies the affected
milestone rows, interactions, compatibility stage, and executable acceptance evidence.
The owner may accept it, request evidence, defer it, or refuse it. Silence and popularity
are not acceptance.

An accepted proposal that changes language law receives an ADR. A proposal does not
become active work until its ADR and roadmap row agree. Implementation details that
preserve all observable contracts do not need an ADR.

A question a change cannot settle is raised on the pull request that needs it, with the
choice, the evidence and a recommendation. The integrator decides it against the north star
in [AGENTS.md](AGENTS.md) and records the answer in the file that owns it; the owner may
overturn any decision by a record. A security report follows [SECURITY.md](SECURITY.md).

## Escalation and conflicts

When code, specification, design prose, and an ADR disagree, the current ADR wins. Stop
the conflicting work and reduce the disagreement to a concrete program, security finding,
proof conflict, or reproducible measurement. The owner resolves the conflict by one of:

1. correcting the implementation or prose to match current law;
2. recording an explicit limitation and moving the work to its owning milestone; or
3. accepting a superseding or amending ADR before the conflicting behavior lands.

Review disagreements follow the same evidence-based path. A conduct concern is separate from
a proposal's technical merits. To raise one privately, use the
[private reporting form](https://github.com/wizards-ecosystem/wizards-ink/security/advisories/new)
described in [SECURITY.md](SECURITY.md).

## Supersession

Accepted records are never edited into a contradictory meaning. A replacement record
names every record and section it supersedes or amends, explains the evidence that
reopened the choice, states migration impact under ADR-0126, and updates the decision
index, roadmap, specifications, designs, and executable gates in the same change.

Before a declared compatibility baseline, the owner may supersede any decision through
that process. After a baseline, the migration law applies. At 1.0, this governance model
itself must be reviewed and either reaffirmed or replaced with the maintainer and release
authority intended for the public project.

## Delegation

The owner may delegate a subsystem, release task, or review boundary to a maintainer who
has demonstrated judgment in that area and explicitly accepted responsibility. Delegation
is scoped and revocable; it does not silently transfer language-design or release authority.
The delegate records decisions at the same evidence level required of the owner.

A delegation of paths is written down as a lane in [docs/lanes.md](docs/lanes.md): the
repository paths one contributor may write, and the ready roadmap rows they are working.
The owner writes that page, as with the roadmap, and a task's request still names the
exact paths for one task ([CONTRIBUTING.md](CONTRIBUTING.md#task-boundaries)).

One integrator owns `main`: the owner, or a contributor the owner names in
[docs/lanes.md](docs/lanes.md). Only the integrator updates `main`, by merging reviewed work as it is ready;
the landing check runs once per batch ([CONTRIBUTING.md](CONTRIBUTING.md#handing-work-to-main)). The integrator merges, resolves
conflicts and returns a failing branch to its author. It also owns the completion and
verification of the work and holds milestones (next section). It decides nothing else the
owner decides. Through M2 it declared only as the release delegate
[ADR-0167](docs/decisions/0167-the-integrator-declares-m1-rows-as-release-delegate.md)
and [ADR-0200](docs/decisions/0200-the-integrator-declares-m2-on-what-a-tier-runs.md)
named.

## Releases and publication

Only the owner publishes an artifact, places a `v*` tag, or makes a release claim; the
repository becomes public when the integrator finds the checklist of
[ADR-0235](docs/decisions/0235-the-repository-goes-public-when-a-checklist-holds-and-work-lands-on-main-continuously.md) true. Planned behavior is never published as shipped behavior.

From M3 on, the integrator named in [docs/lanes.md](docs/lanes.md) holds roadmap rows,
delivery stages, milestones and gates, with no separate owner declaration
([ADR-0218](docs/decisions/0218-the-integrator-holds-a-milestone-on-retained-evidence-and-fresh-agents-stand-in-for-outside-readers.md)).
Holding Gate 1 creates the first supported internal language level. A milestone or gate is
held when three things are true:

- every clause of its acceptance has run green at one revision on the reference host;
- the evidence is retained at an annotated `evidence-*` tag on a commit outside `main`;
- its page in `docs/declarations/` names the revision, the rows, the record and the tag.

Holding also includes three pieces of verification:

- an adversarial audit of the record's claims, read again by a fresh agent that did not write
  the work;
- a review of the cumulative diff since the last evidence tag;
- the record's list of known limitations.

The record binds the revision to the required tests, retained evidence, limitations,
compatibility promise, artifacts, and public wording, row by row. One record may hold every
row whose acceptance holds at its revision, and its evidence may be the merge and nightly
runs already retained there
([ADR-0148](docs/decisions/0148-checks-run-in-tiers-and-rows-are-declared-in-batches.md)).
The integrator writes the record by hand from the retained manifests. A row holds on its
acceptance as written, and only a record changes an acceptance.

The owner may overturn any holding by a record. Holding Gate 2 makes a candidate eligible
for release, but the release itself is the owner's act. M0 was declared by the owner, and M1
and M2 by the release delegates named above. Their records say "declared", which reads as
"held".

Security reports follow [SECURITY.md](SECURITY.md) and do not wait for roadmap priority.
A public preview cannot ship until its release record names a private reporting route,
supported versions, disclosure process, and response owner.

## Amendments

Before 1.0, the owner amends this document through an ADR-backed change. The change names
the failure in the current process and the evidence for the replacement. At 1.0, the
release gate must state the continuing amendment and succession rules explicitly.
