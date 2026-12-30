# Contributor lanes

A lane is a set of repository paths one contributor may write, and the ready roadmap rows
they are working, so several contributors can work at once without editing the same file
([ADR-0144](decisions/0144-concurrent-work-is-partitioned-by-lane.md)). The owner writes this
page; it is the written form of the delegation [GOVERNANCE.md](../GOVERNANCE.md) describes.
No lane is active. A row is **ready** when it is `open` in [ROADMAP.md](../ROADMAP.md) and
every row it depends on is `held`, except those marked `(hold)`, which gate only its holding
([ADR-0149](decisions/0149-a-row-starts-on-its-design-and-holds-on-its-evidence.md)).

The **integrator** is the session overseeing the current milestone, working under the
owner's account, and the only contributor who updates `main`
([ADR-0235](decisions/0235-the-repository-goes-public-when-a-checklist-holds-and-work-lands-on-main-continuously.md)): it merges
reviewed work onto `main` as it is ready and runs the landing check once per batch. It holds roadmap rows, delivery stages, milestones
and gates, starting with [Gate 1](launch/readiness.md#gate-1-foundation-and-bootstrap-baseline),
on retained evidence with no owner declaration, owns their completion and verification, and
meets any requirement for outside people with fresh agents, which are weaker evidence
([ADR-0218](decisions/0218-the-integrator-holds-a-milestone-on-retained-evidence-and-fresh-agents-stand-in-for-outside-readers.md)).
The owner may overturn any holding by a record.

## Parked ready rows

- G-029, G-092 and G-110 are standing rows whose M1 stages are declared; each later stage
  arrives with the row the [later-stages table](../ROADMAP.md#later-stages-of-m1-obligations)
  names.
- G-120: extending Core before a construct ships is a standing duty of the row that ships it.
- G-121 is a standing row ([ADR-0239](decisions/0239-seven-corrections-close-the-gate-1-audit.md)):
  the Gate 1 record cites its `argued` cases, and the theory track starts when Core stops moving at
  M4 (ADR-0234).
- G-136: six sessions ran on 2026-12-19 under the
  [agent reader rules](../evals/predictability/protocol.md#agent-readers).
  The repairs require [follow-up](../evals/predictability/protocol.md#follow-up-in-three-steps)
  before sign-off ([ADR-0166](decisions/0166-the-reader-study-gates-the-public-preview.md), ADR-0218).
- G-137: the comparison uses at least three complete rounds per declared client and model,
  with identical tool versions. Any compatible client can supply the rehearsal's evidence
  ([ADR-0265](decisions/0265-rehearsals-qualify-clients-without-requiring-a-vendor.md)).
- G-111: the baseline is a gate record the integrator holds under ADR-0218.
- G-139: the Windows and macOS runs of `platforms.yml` need GitHub's runners, which are free for a public repository
  ([ADR-0200](decisions/0200-the-integrator-declares-m2-on-what-a-tier-runs.md)).
- G-123, G-130 and G-131: launch copy waits on the content it describes.

## Reserved paths

No task is ever given these: each is a record the owner alone changes.

- `ROADMAP.md`: only the owner adds or moves a row.
- `STATUS.md`: the single current-state source.
- `GOVERNANCE.md`: who decides, delegates, and releases.
- `CONTRIBUTING.md`: the contribution and task-boundary procedure.
- `AGENTS.md` and `CLAUDE.md`: the working standards and their tool-specific import.
- `docs/README.md`: the fact-ownership map.
- `docs/lanes.md`: this page.
- `docs/decisions/`: a record is accepted by the owner.
- `docs/launch/claims.md`: what may be said publicly.
- `docs/launch/readiness.md`: the release gates.
