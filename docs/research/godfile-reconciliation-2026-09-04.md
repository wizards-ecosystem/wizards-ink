# Godfile reconciliation, 2026-09-04

This record traces the owner-approved decisions in
[godfile-2026-09-03.md](archive/godfile-2026-09-03.md) into current law and the dependency-ordered
program. It is evidence, not law: accepted ADRs, normative specifications, and decided
design documents win if this record is ever wrong.

The reconciliation changes no compiled Wizzy program. It records future forms as accepted
and unimplemented, keeps [STATUS.md](../../STATUS.md) as the sole current-state source, and
leaves M0 undeclared until the owner applies the gate in
[GOVERNANCE.md](../../GOVERNANCE.md).

## Source-section disposition

The Godfile is a retired source record, not current law and not a second backlog. Every
numbered section has the disposition below. “Discarded” means the named alternative is
closed by a current record; it does not mean the historical evidence was deleted.

| Section | Source material | Disposition | Current home |
| --- | --- | --- | --- |
| 1 | Executive decision | Documented | [ADR-0125](../decisions/0125-wizzy-is-frontier-first-human-first-and-evidence-bound.md) and the staged thesis in [vision.md](../vision.md) |
| 2 | Constitution and explicit non-goals | Documented and discarded | The constitution and surviving non-goals are in [ADR-0125](../decisions/0125-wizzy-is-frontier-first-human-first-and-evidence-bound.md) and [vision.md](../vision.md); rejected directions are bound to records in the [decision index](../decisions/README.md#refused-unless-identity-level-evidence-changes) |
| 3 | Staged stability and compatibility | Documented | [ADR-0126](../decisions/0126-stability-is-earned-in-stages.md) and the three gates in [launch readiness](../launch/readiness.md) |
| 4 | D01 to D18 | Documented | ADR-0125 to ADR-0136, with the exact ownership map below |
| 5 | Program order and preview blockers | Documented | The [ROADMAP program map](../../ROADMAP.md#program-map), milestone dependencies, and Gate 2 |
| 6 | Proposed ADR reconciliation and landing rule | Documented | ADR-0125 to ADR-0136 and the record template in [CONTRIBUTING.md](../../CONTRIBUTING.md#decision-record-template) |
| 7 | Master change ledger | Documented | All 75 items have one dependency-bearing row in [ROADMAP.md](../../ROADMAP.md) |
| 8 | Active, committed, deferred, and refused scope | Documented and discarded | [Roadmap subtraction](../../ROADMAP.md#roadmap-subtraction) retains every category; the decision index records why each refused direction lost |
| 9 | Foundation Baseline checklist | Documented | [Gate 1](../launch/readiness.md#gate-1-foundation-and-bootstrap-baseline) and G-111 |
| 10 | Public preview checklist | Documented | [Gate 2](../launch/readiness.md#gate-2-public-preview) and G-115 to G-117 |
| 11 | 1.0 direction | Documented | [Gate 3](../launch/readiness.md#gate-3-10-stability) and M7 |
| 12 | Audit coverage map | Documented | Its attacks are owned by the cited G rows; prior security findings have durable disposition in the [security audit ledger](security-audit-ledger-2026-09-04.md) |
| 13 | Immediate next slice | Documented and discarded | M0 and the G-020/G-021 opening order are in ROADMAP; the proposed pre-publication issue ledger is explicitly refused by [ADR-0126](../decisions/0126-stability-is-earned-in-stages.md) in favor of tested local milestone tables |
| 14 | Completion rule | Documented | [GOVERNANCE.md](../../GOVERNANCE.md), the milestone gates, retained gate records, and repository tests now carry the rule |

The active and committed lists point to their G rows. Every deferred and refused entry
points to the record that owns its re-entry or refusal rule. Material not carried forward
is therefore explicit subtraction, not a forgotten note.

## Decision closure

| Owner decision | Current record | Reconciled edge |
| --- | --- | --- |
| D01 to D03 | [ADR-0125](../decisions/0125-wizzy-is-frontier-first-human-first-and-evidence-bound.md) | Identity, audience, and technical-leverage thesis replace the retired project framing |
| D04 | [ADR-0127](../decisions/0127-self-hosting-closes-the-compiler-not-the-runtime.md) | Rust is stage 0; the production compiler and first-party tools close at the fixed point |
| D05 | [ADR-0128](../decisions/0128-there-are-two-foreign-boundaries.md) | Wasm components and generated native C-ABI bindings have distinct trust boundaries |
| D06 and D16 | [ADR-0129](../decisions/0129-a-conventional-host-runs-open-and-a-build-runs-sealed.md) | Conventional hosts have open, audit, and restricted modes; builds are sealed and plugin-driven |
| D07 | [ADR-0130](../decisions/0130-a-bug-kills-a-fault-domain-and-a-supervisor-reports-it.md) | Panics never resume; explicit supervision observes a failed domain from outside |
| D08 | [ADR-0005](../decisions/0005-colorless-concurrency.md), [ADR-0078](../decisions/0078-contracts-use-clauses-not-closed-syntax.md), reaffirmed by ADR-0125 | Suspension remains inferred, queryable, and absent from source spelling |
| D09 | [ADR-0131](../decisions/0131-identity-lives-in-an-owned-graph-domain.md) | The ordinary heap remains acyclic; owned graph domains carry explicit identity |
| D10 and D11 | [ADR-0132](../decisions/0132-a-resource-may-move-between-tasks-atomically.md) | Eligible resources move atomically; ordinary data keeps value semantics across tasks |
| D12 | [ADR-0080](../decisions/0080-uses-projects-nominal-captures.md), reaffirmed by ADR-0125 | Public `uses` remains a ceiling and inferred exercise remains separate |
| D13 | [ADR-0133](../decisions/0133-an-interface-is-conformed-to-explicitly.md) | User interfaces require explicit coherent conformance and use ordinary UFCS functions |
| D14 | [ADR-0134](../decisions/0134-systems-numerics-and-bytes-are-ordinary-types.md) | Fixed widths, unsigned integers, `Byte`, `Bytes`, bit operators, and raw floats are one ordinary type-family decision |
| D15 | [ADR-0135](../decisions/0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md) | Tasks, values, moved resources, and actors are the ordinary concurrency hierarchy |
| D17 | [ADR-0136](../decisions/0136-six-ergonomic-changes-close-the-syntax-faucet.md) | Six accepted M1 changes spend the remaining pre-baseline syntax budget |
| D18 | [ADR-0126](../decisions/0126-stability-is-earned-in-stages.md) | Foundation, preview, and 1.0 stability are separate declared language levels |

## Program closure

All 75 godfile ledger items, ranging from G-001 through G-133, have one home in the
milestone tables of [ROADMAP.md](../../ROADMAP.md). Dependencies are named there rather
than duplicated here.
The immediate M0 artifacts are:

- ADR-0125 through ADR-0136 and the complete decision index;
- the M0 through M7 program map and milestone tables;
- the identity register and feature-subtraction rubric in
  [docs/vision.md](../vision.md);
- the pre-1.0 decision, escalation, supersession, delegation, release, and security-report
  paths in [GOVERNANCE.md](../../GOVERNANCE.md);
- the unified failure-domain and cross-feature tables in
  [docs/design/interactions.md](../design/interactions.md);
- the F-01 to F-17 [security audit ledger](security-audit-ledger-2026-09-04.md), with
  each historical finding bound to a regression gate or an explicit open boundary;
- the staged thesis and status blocks, the foundation-law matrix, and their executable
  consistency gates.

The next code-facing slice remains G-020 and G-021: remove the giant-stack execution
contract and centralize speculative checker transactions before expanding the M1 surface.

## Supersession audit

Each pre-existing record touched by the new decisions carries a forward pointer to its
superseding, amending, extending, or reaffirming record. The decision index names every
current record exactly once, and the
[foundation-law matrix](foundation-law-matrix.md) indexes every numbered ADR with an honest
backend and evidence status.

Accepted future syntax remains a landing site until its implementing record updates the
lexer, parser, formatter, specification, corpus, and migration status together. No wording
in this reconciliation turns an accepted form into a shipped form.

## Remaining disagreements

No unresolved contradiction or orphaned plan between the Godfile and the reconciled tree
was found. Open implementation work is not a contradiction: it remains explicit in STATUS
and assigned to M1 through M7. A future disagreement is added here only after it has been
reduced to the exact records, program, and evidence that require supersession.

## Verification

The repository gates check that every ADR is present in the decision index and foundation
matrix, every research record is indexed, all eighteen decisions and seventy-five ledger
items are represented exactly once, roadmap dependencies are acyclic, F-01 to F-17 are
complete, the thesis and status blocks have one source, the identity and evidence
vocabularies are closed, and the two interaction tables have no missing row or cell. The
site staging pipeline resolves every local documentation link, including the artifacts
that this reconciliation completes.

Passing those gates makes this slice internally consistent. It does not declare M0 held,
raise an evidence class, or claim that any M1 to M7 behavior exists.
