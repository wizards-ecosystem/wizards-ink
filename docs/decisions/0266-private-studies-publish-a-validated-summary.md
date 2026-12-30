# ADR-0266: Private studies publish a validated summary

- Status: accepted
- Date: 2026-12-29
- Extends: [ADR-0174](0174-evidence-lives-outside-the-tree-and-a-declaration-is-a-page-plus-a-tag.md), [ADR-0218](0218-the-integrator-holds-a-milestone-on-retained-evidence-and-fresh-agents-stand-in-for-outside-readers.md)

## Problem

The owner retains study transcripts privately and publishes summaries. The release validator
instead fetches raw transcripts from public Git history. Requiring public raw material makes
the approved privacy choice incompatible with publication.

## Program

The release rehearsal of the checked [agent tasks](../../evals/agents/tasks/) is the worked
case. Its private record is validated by `scripts/export_agent_rehearsal.py` and bound to C
by `scripts/release_evidence.py`; the release workflow validates the public summary.

## Decision

Full prompts, transcripts, projects, command results and independent review stay outside
public Git. Their complete private validation remains mandatory. The private validator checks
the full rehearsal matrix, paired inputs, actual command results, safety judgments and
compiler, skill and source provenance before it can export a public summary. Its independent
review receipt binds the private record and every reviewed transcript and grader. Distinct
launch commitments and reviewer identity record the freshness and independence judgments.

The summary contains only explicitly selected public client identities, trusted case
identifiers, bounded outcome fields, counts and hashes. It includes every required attempt,
failure and trigger result, source and language levels, candidate archive digests and the
bootstrap fingerprints needed to bind the compiler. It carries commitments to the full private
record, file manifest and review. Raw text, project filenames, local paths and arbitrary error
or metadata strings are not exported.

For release qualification, E is a commit whose sole parent is C and whose sole addition is
the canonical summary at the version's retained-summary path. The publisher checks that tree
before pushing; CI checks it again. The verified signed release tag at C contains exactly one
`Wizzy-Agent-Evidence: E` line. A mutable repository variable cannot redirect the evidence
after the tag is signed.

Public CI verifies the summary's schema, complete behavioral matrix and binding to C, the
packaged skill, official build and candidate compiler. It does not revalidate the private
transcript bytes. Hashes alone prove neither execution nor reviewer independence. The signer
confirms the full private validation and independent review before signing C and E's identity.
The public record states that evidence class and retains its limits.

Before signing, the signer reruns the private export against the reviewed record, review
receipt and explicit public client selection, then compares its exact bytes with E's summary.
The normal `release_evidence.py create` command performs that fresh export and exact-byte
check; it does not accept a standalone summary as its input.

The release environment review precedes the first GitHub Release or crate publication.
The production environment review precedes site production publication. GitHub's verified
signed-tag check and both protected environments remain required. This uses their existing
credentials and approvals, with no new service or signing key.

This replaces ADR-0174's requirement that a reader can open every private study payload and
ADR-0218's requirement to place those raw payloads at the public evidence tag. Their retention,
failure reporting, uncoached-session and independent-review requirements remain. Previously
published evidence keeps its historical meaning and is not rewritten.

## Rejected

- Publishing the raw sessions would disclose material the owner retains privately.
- Keeping only a hand-written public result would lose the full matrix and its binding to
  reviewed commands, projects, transcripts and official compiler artifacts.
- Selecting E through a mutable repository variable would leave the signed release identity
  unable to determine which evidence authorized publication.

## Interactions

Language semantics, memory, effects, authority and concurrency do not change. Tooling keeps
the complete private grader and safety checks, exports selected public fields and checks the
signed release binding. Native and component artifact checks and self-hosting fingerprints
remain required. Existing protected release and production environments govern publication.

## Migration status

This changes release evidence retention, with no source or language-level migration. Existing
published records keep their meaning. A new release uses the canonical summary contract.

## Acceptance

Gate 2 retains full private validation and independent review, exports every required result,
and rejects a stale source, altered transcript, rejected review, malformed E, changed archive
or unsigned evidence binding before publication.

## Rationale

One validated private record supplies both the complete review and the bounded public
summary. The signed tag fixes E's identity while preserving the owner's privacy choice.

## Revisit if

The retained private material cannot reproduce its summary, or a privacy-preserving independent
verification method can establish more without disclosing the raw material.
