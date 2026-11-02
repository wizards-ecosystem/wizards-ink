# ADR-0041: Where the Evidence Comes From

- Status: accepted
- Date: 2026-08-24
- Amends: [ADR-0016](0016-corpus-split-and-gates.md)

## Problem

[ADR-0016](0016-corpus-split-and-gates.md) gates every decision on evidence: *a program
that should work and does not*. It is what defers `query fn`, Verona-style regions,
priority-annotated channels, cycle collection and open information-flow lattices, and
nearly every "Revisit if" in the corpus is a restatement of it.

Nothing produces that evidence. The corpus is seventeen programs written by the language's
own designers as design tests, and adoption is deliberately not the success metric
([ADR-0023](0023-theory-first.md) §1) — a coherent stance that also removes the only
mechanism these conditions could ever fire from. As written, "revisit if a real program
needs it" means "never", and a design error that would surface in the hundredth program
cannot surface in seventeen written to demonstrate the design.

A second defect sits in the same rule. It is stated universally and applied in two modes,
and the second mode has never been written down.

## Decision

**1. The evidence is generated. A program corpus at volume, written by agents against the
compiler, and kept when it breaks.**

- `wzi` grows a corpus-generation harness that asks agents for Wizzy programs against a
  task list — no example corpus in context, only the spec, the compiler's own queries and
  its diagnostics, which is the situation a new user is in.
- Every program is run through `check`, `fmt`, `run` and `test` on both backends. What
  fails is triaged into three buckets: **a compiler bug** (fix it), **a diagnostic that
  did not teach** (fix the diagnostic), and **the language made this hard to say** — the
  third bucket is the evidence ADR-0016 asks for, and it is the one that reopens
  decisions.
- The generated programs are **not** promoted into `examples/`. The acceptance corpus
  stays hand-written and curated ([ADR-0016](0016-corpus-split-and-gates.md)); generated
  programs are a stress population, and the ones that expose a real defect graduate
  individually with a human reason attached.
- Volume and model are recorded with each run, because a finding is about the language only
  if it does not move when the model does.

This is the one evidence source uniquely available to this project. The thesis
([vision.md](../vision.md)) is that a compiler which can answer *what can legally appear
here* lets an agent write correct code without a training corpus. Generating programs at
volume is therefore not only how the design gets evidence — it is the experiment that
tests the central claim, and a low pass rate is a finding about Wizzy either way.

**2. ADR-0016's rule has two modes, and both are now written.**

- **Additions are evidence-gated.** A new feature, mechanism or syntax lands when a program
  that should work does not. This is ADR-0016 unchanged, and it is what defers `query fn`,
  regions and the rest.
- **Restrictions and reservations are taken before the evidence**, when the restriction is
  cheap now and expensive later. [ADR-0031](0031-liveness.md)'s endpoint linearity,
  [ADR-0032](0032-shared-acyclic.md)'s acyclicity, [ADR-0033](0033-information-flow.md)'s
  fixed label lattice and the grammar reservations were all taken this way, correctly, and
  none of them had a failing program behind it. A restriction removes a future; taking it
  after an ecosystem has used that future is not a decision anyone gets to make.

The asymmetry is the point: adding is reversible and cheap to defer, restricting is
irreversible and expensive to defer. A proposal states which mode it is in.

## Rationale

Two alternatives were weighed and are not refused, only unscheduled.

**Port a substantial real program.** The deepest signal per program — a real compiler or
service surfaces friction that examples cannot — and the slowest. It also risks
generalizing one program's needs. Recorded as the right v0.3 exercise once the capability
runtime and the standard library's outer ring make a serious program expressible at all.

**An adversarial corpus written by a non-decider.** Closest to the method that produced
[research/](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/README.md) and effective for the same reason. It needs a second person, and
the project does not have one. If it acquires one, this is what they should do first.

Generated volume is chosen because it is available now, repeatable, cheap enough to run
every release, and doubles as the experiment for the AI-usability criterion. Its weakness
is honest and stated: an agent's failure is ambiguous between "the language is hard to say
this in" and "the model is bad at Wizzy", which is exactly why the triage has three buckets
and why the model is recorded with the run.

## Consequences

- The harness is v0.2 remainder work, not v0.3 — the v0.2 exit gate is the first
  interpretation of ADR-0016 that has real weight, and it should not be the first one made
  without evidence.
- `wzi` gains no new user-facing command. This is toolchain infrastructure and lives beside
  the differential test.
- Every "Revisit if" in the corpus becomes checkable rather than rhetorical. That includes
  the ones this project would rather not have fire.
- ADR-0016 is amended, not superseded: its corpus split, its gates, and its rule for
  additions all stand.

## Revisit if

Two consecutive generation runs produce no bucket-three findings. That is either a language
with no remaining rough edges or a harness asking the wrong questions, and the honest
assumption is the second — the answer is a superseding ADR changing what the harness asks,
not dropping the evidence source.
