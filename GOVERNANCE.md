# Governance

Wizzy is owner-led before 1.0. The language owner is the final authority for language
design, roadmap scope, compatibility baselines, and releases. Contributions are welcome;
acceptance is based on evidence and fit with the recorded design, not on a vote.

This policy implements [ADR-0125](docs/decisions/0125-wizzy-is-frontier-first-human-first-and-evidence-bound.md)
and the staged stability policy in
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

## Escalation and conflicts

When code, specification, design prose, and an ADR disagree, the current ADR wins. Stop
the conflicting work and reduce the disagreement to a concrete program, security finding,
proof conflict, or reproducible measurement. The owner resolves the conflict by one of:

1. correcting the implementation or prose to match current law;
2. recording an explicit limitation and moving the work to its owning milestone; or
3. accepting a superseding ADR before the conflicting behavior lands.

Review disagreement follows the same path. Repeating preferences is not escalation;
bringing stronger evidence is. Conduct or safety concerns may be raised privately to the
owner and are handled separately from the technical merits of a proposal.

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

## Releases and publication

Only the owner, or a named release delegate, declares a milestone held, creates a language
level, publishes an artifact, changes repository visibility, or makes a release claim.
The declaration binds one source revision to the required tests, retained evidence,
limitations, compatibility promise, artifacts, and public wording. Planned behavior is
never published as shipped behavior.

Security reports are not design votes and do not wait for roadmap priority. Until a public
reporting route exists, report a suspected vulnerability to the owner through the private
channel by which repository access was granted, without placing exploit details in a
public issue. A public preview cannot ship until its release record names a private
reporting route, supported versions, disclosure process, and response owner.

## Amendments

Before 1.0, the owner amends this document through an ADR-backed change. The change names
the failure in the current process and the evidence for the replacement. At 1.0, the
release gate must state the continuing amendment and succession rules explicitly.
