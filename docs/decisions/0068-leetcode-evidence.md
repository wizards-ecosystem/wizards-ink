# ADR-0068: A Graded Problem Catalogue, With Complexity as a Gate

- Status: accepted
- Date: 2026-08-25
- Amends: [ADR-0041](0041-evidence-source.md)

> **Evidence correction (2026-08-26).** A head-index List BFS is linear, and a binary heap
> over List can meet logarithmic push/pop bounds. The catalogue must distinguish a bound
> that is inexpressible, a structure users can implement, and a structure frequent and
> error-prone enough to standardize. The catalogue decision remains accepted. See the
> [foundation audit](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/archive/audit-2026-08-26-foundations.md#complexity-evidence-corrections).

## Problem

[ADR-0041](0041-evidence-source.md) established that Wizzy's design evidence is generated:
agents writing programs against the spec, triaged into compiler bugs, diagnostics that did
not teach, and *the language made this hard to say*. It also named a better source and
ruled it out:

> **An adversarial corpus written by a non-decider.** Closest to the method that produced
> [research/](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/README.md) and effective for the same reason. It needs a second person, and
> the project does not have one. If it acquires one, this is what they should do first.

There is a second defect in the generated channel, unrelated to authorship. A model writing
Wizzy can report that the language was awkward. It cannot report that the language was
**asymptotically too slow**, because nothing in the harness states what the program's cost
was supposed to be. So an entire class of gap — a missing data structure that changes
achievable complexity — is invisible to the only evidence mechanism the project has.

That class is not hypothetical, but it needs precise grading. A user can implement a binary
heap over `List`, and breadth-first search with a monotonically increasing List head is
linear while retaining consumed storage. The evidence question is therefore not only
whether a bound is expressible: it is also whether repeated, error-prone user machinery
earns a trusted standard abstraction. The existing harness records neither distinction.

## Decision

**A graded catalogue of standard algorithm problems becomes a second evidence source,
alongside the generated corpus.**

- A representative subset is chosen to span every problem category — arrays, strings,
  hashing, two pointers, sliding window, stack, binary search, trees, graphs, dynamic
  programming, heaps, intervals, bit manipulation, design.
- Each problem is solved in Wizzy and kept in `generated/problems/`, with the reference
  solution's **stated complexity bound** recorded beside it.
- Each solution is graded on two axes:
  1. **Bound** — can a Wizzy solution meet the stated complexity? A genuine language-level
     miss is a bucket-three finding. If user code can meet it, the record says what data
     structure and machinery were required instead of calling the bound inexpressible.
  2. **Reading** — does it read worse than the reference in Python and Rust? A yes is a
     bucket-three finding about syntax or the standard library.
- Findings enter [ADR-0016](0016-corpus-split-and-gates.md)'s process unchanged: they
  reopen decisions, and each terminates in a record.
- Solutions are **not** promoted into `examples/`. The acceptance corpus stays hand-written
  and curated, exactly as [ADR-0041](0041-evidence-source.md) rules for generated programs.

## Rationale

The catalogue is the second person ADR-0041 said the project lacks. The problems are
authored by people who have never heard of Wizzy, so they cannot be shaped — consciously or
otherwise — to the language's strengths, which is the specific bias a designer-written
corpus cannot escape. That is the whole argument for an adversarial corpus, and it is
available now rather than when a second contributor arrives.

The complexity bound is what makes it sharper than the generated corpus rather than merely
different. It is externally specified, unambiguous, and mechanical to check against a
solution's structure. Paired with the implementation record, it distinguishes a bound the
language cannot express from one users can reach only by repeatedly rebuilding a standard
data structure. Both are valuable findings, but only the first is an expressibility gap.

Two objections, both real.

**These problems are not representative of what Wizzy is for.** True, and the grading is
scoped accordingly: a finding is about a missing structure or an awkward expression, never
about whether the language should optimise for puzzle-solving. Wizzy is aimed at compilers
and systems, and a compiler is made of hash maps, sorting, graph traversal and dynamic
programming — the same primitives the catalogue exercises, without the domain noise.

**Two evidence channels means two processes.** They are one process with two sources. Both
triage into the same three buckets and terminate in the same records; only the input
differs. The generated corpus answers *is Wizzy hard to write*, and the catalogue answers
*is Wizzy able to*.

## Revisit if

The catalogue produces findings that are consistently about puzzle idioms rather than about
the language — bit-twiddling shortcuts, or problems whose reference solutions depend on a
specific standard library. That would mean the subset is chosen badly, and the answer is to
regrade the subset, not to drop the source.
