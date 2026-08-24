# ADR-0016: Example Corpus Split and Evidence-Gated Roadmap

- Status: accepted (amended by ADR-0019)
- Date: 2026-08-23

## Problem
The draft's "immediate next step" required a prototype interpreter running examples
(parallel requests, effect declarations, capability restrictions, HTTP service) that its
own MVP section explicitly deferred to v0.2/v0.3 — the first deliverable needed three
milestones of features. It also scheduled the self-hosted parser before the memory and
generics questions it declared unresolved.

## Decision
The corpus splits: **`examples/v0.1/`** must run on the v0.1 interpreter (hello →
errors → file reading → small CLI; `uses` clauses parsed, unchecked);
**`examples/future/`** are normative *design sketches* — they define what v0.2/v0.3
syntax will look like and are promoted into the runnable corpus when their features land.
Roadmap phases are **gated on evidence, not dates**: the VM's memory engine gates on the
ADR-0010 benchmark suite; self-hosting gates on the memory model surviving one full
stable version. Related small repairs adopted with this ADR: control flow explicitly in
v0.1; `assert` defined as a general builtin; determinism rescoped as a goal (reproducible
builds; runtime nondeterminism only via effects); std imports always `std.`-qualified.

## Rationale
Design from programs inward requires programs the current stage can actually run — and
sketches of what's next, clearly labeled. Gates keep "build prototypes, measure" from
being aspiration.

## Revisit if
N/A — sequencing repairs; superseded naturally as milestones complete.
