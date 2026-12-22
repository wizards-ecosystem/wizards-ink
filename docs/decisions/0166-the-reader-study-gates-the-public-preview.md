# ADR-0166: The reader study gates the public preview

- Status: accepted
- Date: 2026-10-24
- Amends: [ROADMAP.md](../../ROADMAP.md) row G-030, the M1-S6 and M1-S8 exits and the
  M1 completion order; [Gate 2](../launch/readiness.md#gate-2-public-preview)
- Amended by: [ADR-0218](0218-the-integrator-holds-a-milestone-on-retained-evidence-and-fresh-agents-stand-in-for-outside-readers.md)
  (G-136's readers are fresh agents)
- Reaffirms: [ADR-0149](0149-a-row-starts-on-its-design-and-holds-on-its-evidence.md),
  [ADR-0155](0155-milestone-evidence-follows-delivery-stages.md)

## Problem

G-030 requires six independent experienced programmers to predict the behavior of 16
unfamiliar snippets. No such readers are available, and no date is known when they will
be. Every other M1 row is independent of the study, and the study reads a surface that
G-055 closes. Holding M1 open for participants who cannot be recruited stops the roadmap
and adds no evidence.

## Program

The study's materials already exist in
[evals/predictability/](../../evals/predictability/README.md): 16 snippets, a reader
sheet, a protocol and fixed answer keys. `s12_teardown.wzi`, for example, assembles a
struct of resources, fails partway and retries; its key records the exact order in which
the handles close and every function's effect row.
A key is executable: running the snippet reproduces it on any backend that admits the
program.

## Decision

The owner decided on 2026-10-24 that the human study remains required and is not waived,
and that it moves to a new row, G-136, in the M5 table, as a Gate 2 item. G-136 depends on
G-030 and carries G-030's former acceptance unchanged: six independent experienced
programmers, 16 unfamiliar snippets, fixed executable answer keys, first from source and
then with normal tools, the recorded facts, and the repair-and-follow-up rule. A semantic
repair the study requires after the Foundation Baseline follows the migration law of
[ADR-0126](0126-stability-is-earned-in-stages.md).

At M1, G-030 holds on the study's executable foundation. At the declared revision each key
equals its snippet's VM run and `wzi effects --json` output, the native tier gives the same
answer, and the tree walker gives the same answer or refuses the snippet explicitly. The
reader sheet, protocol and keys agree with current law. No claim that programmers predict
Wizzy correctly follows from G-030; G-136 owns that claim.

## Rejected

- Waiving the study. Readability is a non-negotiable constraint under
  [ADR-0125](0125-wizzy-is-frontier-first-human-first-and-evidence-bound.md), and only
  readers can measure it.
- Readers who fail the protocol's independence rules. A study with contaminated readers is
  not the study.
- Holding M1 until participants appear. Nothing else waits on the study, and no date is
  known.

## Interactions

- **Memory, effects, authority, concurrency, native and component boundaries,
  self-hosting:** none; the snippets exercise these features, and this record changes none
  of them.
- **Tooling:** the key tests run every snippet on the VM, the native tier and the tree
  walker, which reports its concurrency refusal where a snippet spawns.
- **Claims:** STATUS.md and the [claims matrix](../launch/claims.md) state no
  predictability result until G-136 holds.
- **Library and semantics:** before G-136's first counted session the snippets and keys may
  change with the language, provided the key tests stay green; the protocol's freeze begins
  at that session.
- **Findings:** WZA-004's predictability question moves with the study to G-136.

## Migration status

M1, pre-baseline. G-030's acceptance is replaced by the executable-key acceptance above;
G-136 is added to M5 with the former acceptance; no language behavior changes.

## Acceptance

G-030 holds when a test runs every snippet on the VM, the native tier and the tree walker
at the declared revision and compares each run and its effect output with the snippet's
key, accepting an explicit tree-walker refusal for a snippet that spawns tasks.
[`crates/wizc/tests/records.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wizc/tests/records.rs) holds G-136 to the six-field row shape and an acyclic
dependency on G-030.

## Rationale

The executable keys are the part of the study a machine can check, and they already guard
the snippets against drift. Moving the human part to the public preview keeps it before
anyone outside the project relies on the language's predictability, which is the claim the
study exists to support.

## Revisit if

Independent readers become available before M5, in which case G-136 can run and hold
earlier, or the study's results require a semantic change after the Foundation Baseline,
which then follows the migration law.

**Amended 2026-11-21 by [ADR-0218](0218-the-integrator-holds-a-milestone-on-retained-evidence-and-fresh-agents-stand-in-for-outside-readers.md).** On 2026-11-21 the owner decided that the project will have no outside reviewers. G-136's readers are therefore six fresh agent sessions, not six independent experienced programmers. Each session reads only the snippets and the reader sheet, first from source and then with normal tools, in a clean environment with no project context. The snippets, the fixed executable keys, the recorded facts and the repair-and-follow-up rule are unchanged. The result is weaker than the study this record decided. It shows whether agents predict Wizzy, and it does not show whether programmers do: an agent shares its model's training and blind spots, and sessions of one model are not independent. No claim that programmers predict Wizzy follows from it. The Rejected bullet "only readers can measure it" still holds for human readability, which this study no longer measures. Before the first counted session, Gate 2 decides how many distinct models make the six sessions independent, how [protocol.md](../../evals/predictability/protocol.md)'s reader, independence and timing rules read for an agent, and what public wording, if any, the result supports.

**Amended 2026-12-22.** The follow-up on a repair runs in three steps instead of two: source alone, source with the repaired language tour, and then normal tools. The same misconception appearing in either of the last two steps, in either reader, on any question of the study, reopens the repair, whatever the repair was made of. The first step is excused only for a repair made entirely of tour, hover or tool text, because the reader has not met it there; for a diagnostic or a language change it counts as well. Repeats from source alone are always published. Six of the ten repaired misconceptions were never held with tools, so the tools alone would not test their repairs. [protocol.md](../../evals/predictability/protocol.md#follow-up-in-three-steps) holds the rule. The first study's counts, snippets, keys and primer are unchanged.
