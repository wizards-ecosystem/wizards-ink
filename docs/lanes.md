# Contributor lanes

A lane is a set of repository paths one contributor may write, and the ready roadmap rows
they are working, so several contributors can work at once without editing the same file.
This page assigns paths and names the integrator; it schedules nothing and never restates a
row. A row is **ready** when it is `open` in [ROADMAP.md](../ROADMAP.md) and every row it
depends on is `held`, except those marked `(hold)`, which gate only its holding
([ADR-0149](decisions/0149-a-row-starts-on-its-design-and-holds-on-its-evidence.md)). Only a
ready row is assigned to a lane. The owner writes this page; it is the written form of the
delegation [GOVERNANCE.md](../GOVERNANCE.md) describes.

The **integrator** is the session overseeing the current milestone, working under the
owner's account, and the only contributor who updates `main`
([ADR-0150](decisions/0150-work-reaches-main-daily-by-reviewed-pull-request.md)): it merges
reviewed work once the merge tier passes. It holds roadmap rows, delivery stages, milestones
and gates, starting with [Gate 1](launch/readiness.md#gate-1-foundation-and-bootstrap-baseline),
on retained evidence with no owner declaration, owns their completion and verification, and
meets any requirement for outside people with fresh agents, which are weaker evidence
([ADR-0218](decisions/0218-the-integrator-holds-a-milestone-on-retained-evidence-and-fresh-agents-stand-in-for-outside-readers.md)).
The owner may overturn any holding by a record.

`python scripts/lanes.py` reports which rows are ready, which lane owns each, and what is
blocked behind what; `--check` is the gate, `--lane <name>` lists a lane's tracked files and
`--covers <lane> <path>` asks about one path. A lane's paths bound what a task contract may
name; the contract is what review enforces
([CONTRIBUTING.md](../CONTRIBUTING.md#task-boundaries)). A path in no lane is ungranted, not
forbidden: the owner may name it in one contract.

## Lanes

`Owns` lists repository-relative path prefixes, space separated. A prefix ending in `/` is a
directory and matches on segment boundaries; anything else is one file. A lane may **read**
anything; the prefixes bound what it may write.

| Lane | Owns | Rows | Holds | Exit |
| --- | --- | --- | --- | --- |

No lane is active. A **launch** lane is drawn and not activated: it would own `docs/launch/`
without its two reserved files, `site/src/content/docs/`, `site/src/pages/` and `README.md`,
and work G-123, G-130 and G-131. A transfer between lanes never holds a roadmap row.

## Shared surfaces

A surface is a path two lanes would otherwise both write. One lane holds it at a time.
`For` names the row the hold serves, and that row belongs to the holding lane.

A **carve-out** lies inside some lane's prefixes and is subtracted from it; `Held by` cycles
between a lane and `free`. A **loan** lies outside every lane and is granted to one; a
released loan is deleted, because a loan nobody holds changes no grant.

| Surface | Path | Why shared | Held by | For |
| --- | --- | --- | --- | --- |

A lane that needs a path outside its grant stops and asks; the owner adds a loan row or sets
`Held by`, and on acceptance sets it back to `free` or deletes the loan. A surface held across
several tasks means a boundary is missing: split the file, do not loosen the rule.

## Parked ready rows

A ready row is assigned to a lane or parked here with the reason.

| Rows | Why parked |
| --- | --- |
| G-029, G-092, G-110 | Standing rows whose M1 stages are declared; each later stage arrives with the row the [later-stages table](../ROADMAP.md#later-stages-of-m1-obligations) names, and none has a lane before one of those starts |
| G-120 | Extending Core before a construct ships is a standing duty of the row that ships it, not a lane of its own |
| G-121 | The theory track takes no lane; G-120's M1 stage gives it the Core it starts from |
| G-136 | The study's readers are six fresh agent sessions, and Gate 2 first decides how the protocol's reader rules read for an agent; it is a Gate 2 item under [ADR-0166](decisions/0166-the-reader-study-gates-the-public-preview.md) and [ADR-0218](decisions/0218-the-integrator-holds-a-milestone-on-retained-evidence-and-fresh-agents-stand-in-for-outside-readers.md) |
| G-137 | The agent comparison runs on the rehearsal's hosts and models, which the owner operates, like the agent rehearsal itself |
| G-111 | The baseline is a gate record the integrator holds under ADR-0218, not work a lane builds |
| G-139 | The Windows and macOS runs need hosted runners the project does not have yet ([ADR-0200](decisions/0200-the-integrator-declares-m2-on-what-a-tier-runs.md)) |
| G-123, G-130, G-131 | Launch copy waits on the content it describes; the launch lane above activates when it does |

## Reserved paths

No lane is ever granted these: each is a record the owner alone changes.

| Path | Why reserved |
| --- | --- |
| ROADMAP.md | Only the owner adds or moves a row |
| STATUS.md | The single current-state source |
| GOVERNANCE.md | Who decides, delegates, and releases |
| CONTRIBUTING.md | The contribution and task-boundary procedure a lane works under |
| AGENTS.md | The working standards a lane works under |
| CLAUDE.md | The tool-specific import of those standards |
| docs/README.md | The fact-ownership map |
| docs/lanes.md | This page: the record of delegation |
| docs/decisions/ | A record is accepted by the owner |
| docs/launch/claims.md | What may be said publicly |
| docs/launch/readiness.md | The release gates |
