# Wizzy documentation map

This page is the entry point to the repository's documentation: where each kind of fact
lives, which reading path fits a task, and how a change travels from owner to view.

It states no fact of its own: every claim about the language, its status, or its plan
belongs to one of the files below, and this page only points at them.

## Reading paths

| Task | Read, in order |
| --- | --- |
| Understand what Wizzy is | [vision.md](vision.md) for the thesis, identity register, and subtraction rubric; the [specification index](spec/README.md); the running programs in [examples/v0.1/](../examples/v0.1/) and [examples/v0.2/](../examples/v0.2/) |
| Know what works today | [STATUS.md](../STATUS.md), the only current-state page; [ROADMAP.md](../ROADMAP.md#program-map) for what is planned and in what order |
| Contribute a change | [CONTRIBUTING.md](../CONTRIBUTING.md), [AGENTS.md](../AGENTS.md), and [GOVERNANCE.md](../GOVERNANCE.md); then the owning record and roadmap row of the thing being changed |
| Investigate a decision | the [decision index](decisions/README.md) for the record and the researched-and-refused ledger; the [foundation matrix](research/foundation-law-matrix.md) for the record's governing edge, supersessions, spec chapter, backend status, fixtures, and evidence class; the record's own Revisit-if for what would reopen it |
| Execute the next milestone | the [program map](../ROADMAP.md#program-map) and the open rows of the active milestone table, each of which states what holding means; the [decision points](../ROADMAP.md#decision-points) for what is deliberately undecided and when it gets decided; the [latest declaration](research/milestone-declarations-2026-09-06.md) for what is held and under which limitations; [launch/readiness.md](launch/readiness.md) for the gate each milestone closes |
| Review the research | the [research index](research/README.md), whose lifecycle column says how to read each record; the six pillar studies ([effects](research/effects.md), [memory](research/memory.md), [value semantics](research/value-semantics.md), [authority](research/authority.md), [syntax and tooling](research/syntax-tooling.md), [runtime](research/runtime.md)); the two alignment audits ([2026-08-23](research/archive/alignment.md), [2026-09-03](research/alignment-2026-09-03.md)); the [documentation reset](research/documentation-reset-2026-09-06.md) for dated evidence records, cluster dispositions, and open experiments |
| Make a public claim | [launch/claims.md](launch/claims.md) first, then [launch/positioning.md](launch/positioning.md) for the vocabulary |
| Change documentation | [writing.md](writing.md) for the voice, the page forms, and the review checklist; then the owner of the fact from the table below |

## Who owns which fact

A fact has one owner. Every other page links to the owner, stages a copy that a test binds
to it, or teaches around it without restating it.

| Fact | Owner | Everyone else |
| --- | --- | --- |
| Identity, goals, non-goals, the identity register, the subtraction rubric | [vision.md](vision.md) | The thesis paragraph is copied byte for byte into the README and positioning, and `crates/wizc/tests/thesis.rs` binds the copies |
| What a program means | [spec/](spec/README.md) | Design pages give rationale and yield to the chapter where they differ |
| Why a choice was made, what it rejected, what would reopen it | [decisions/](decisions/README.md) | A record is never edited into a contradictory meaning; a new record supersedes it |
| How the architecture works and how features interact | [design/](design/) and [design/interactions.md](design/interactions.md) | Teaching pages may explain a mechanism; they may not carry an implementation status |
| The typed calculus, its rule index, and the evidence vocabulary | [formal/core.md](formal/core.md), [formal/core-index.md](formal/core-index.md), [design/formal.md](design/formal.md) | The seven evidence classes are defined once, in design/formal.md, and `claims.rs` enforces their use |
| What holds in this tree and its limitations | [STATUS.md](../STATUS.md) | The README and the site stage its status block; no other page restates a status |
| Each foundation's governing record, spec chapter, backend status, fixtures, and evidence class | [research/foundation-law-matrix.md](research/foundation-law-matrix.md) | STATUS summarizes by area; the matrix is per record and `law.rs` keeps it complete |
| What is planned, in what order, with what acceptance | [ROADMAP.md](../ROADMAP.md) | A research record may propose; only a roadmap row schedules, and only the owner adds or moves one |
| What a milestone declaration bound | The dated declaration record indexed in [research/](research/README.md) | ROADMAP carries the held marker and links the declaration |
| Measured performance and scale | [benchmarks/memory/RESULTS.md](../benchmarks/memory/RESULTS.md) and [benchmarks/scale/RESULTS.md](../benchmarks/scale/RESULTS.md) | STATUS keeps one summary; every other surface links rather than quoting rows |
| What may be said publicly and with which caveat | [launch/claims.md](launch/claims.md) | Every public surface is checked against its forbidden list |
| Release gates and their checklists | [launch/readiness.md](launch/readiness.md) | ROADMAP names the gate each milestone closes |
| Dated evidence: studies, proposals, implementation records, live audits | [research/](research/README.md) | Nonnormative; a record's date is the state it examined, never a current claim |
| Closed handoffs, retired plans, preserved studies, finished audits | [research/archive/](research/README.md#archive) | Kept for the trail behind a dated banner; never a live instruction, and `law.rs` keeps live records out of it |
| How documentation is written and reviewed | [writing.md](writing.md) | AGENTS.md and CONTRIBUTING.md point at it; no other file restates its rules |

## Lifecycle labels

- **Law**: accepted records and the specification. Changed only by supersession.
- **Design**: decided architecture. Corrected to match law when the two disagree.
- **Current state**: STATUS.md and the foundation matrix. Changed whenever the tree changes.
- **Plan**: ROADMAP.md and the readiness gates. Changed by an owner decision, never by drift.
- **Evidence**: everything under research/, dated. Never rewritten; corrected by a dated note
  or by a later record that the index points to. A record whose work has closed moves to
  research/archive/ with a banner, and its links follow it.
- **View**: the site, the README's copied blocks, the agent skill's generated reference, and
  the machine-readable exports. Regenerated, never edited by hand.

## Changing a fact

1. Find the owner in the table above. If two files seem to own the same fact, the one in
   the table does; the other is a copy to remove or a link to restore.
2. If the fact is a decision, do not edit the record. Write the superseding record
   ([CONTRIBUTING.md](../CONTRIBUTING.md#how-decisions-get-made),
   [GOVERNANCE.md](../GOVERNANCE.md#supersession)) and update the decision index, the
   matrix row, the affected spec chapter and design pages, and the roadmap row in the same
   change.
3. If the fact is current state, change STATUS.md and the matrix row, then the acceptance
   or evidence the roadmap row names, and the readiness box and claims row when a gate or a
   public claim moves.
4. Regenerate the views and run the gates: `cargo test` for the documentation tests
   (`law.rs`, `thesis.rs`, `program.rs`, `records.rs`, `claims.rs`, `links.rs`,
   `core_law.rs`), `pnpm --dir site check` to stage and verify the site, and
   `node scripts/generate_agent_reference.mjs --check` for the agent reference.
5. Do not open a new audit, handoff, or plan file for the session. A dated research record
   is warranted only when durable evidence needs a home the owners above do not provide,
   and it enters [research/README.md](research/README.md) with its disposition.

## What is not documentation

`docs/research/artifacts/` holds hashed raw evidence and is deliberately not staged.
`examples/future/` holds design sketches that only have to lex; `examples/v0.1/`,
`examples/v0.2/`, `examples/v0.3/`, and `examples/site/` are the gated acceptance
programs. `generated/` holds evidence populations and the compiler-shaped rehearsal.
`evals/` holds the audit suite and the release rehearsal, and it fixes nothing.
