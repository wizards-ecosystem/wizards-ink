# Contributor lanes

A lane is a set of repository paths one contributor may write, and the ready roadmap rows
they are working. Lanes exist so several contributors can work at once without two of them
editing the same file. This page assigns paths; it schedules nothing.

[ROADMAP.md](../ROADMAP.md) owns what is planned, in what order, and with what acceptance,
and its `Status` column says which rows hold. A row is **ready** when it is `open` and every
row it depends on is `held`, except the dependencies marked `(hold)`, which gate only its
declaration
([ADR-0149](decisions/0149-a-row-starts-on-its-design-and-holds-on-its-evidence.md)).
Only a ready row is assigned to a lane, so no lane builds on a design that is still moving;
the report lists the hold edges each assigned row still waits on. This page names row ids
and never restates a row.

The owner writes this page, as with ROADMAP.md and STATUS.md. It is the written form of the
scoped, revocable delegation [GOVERNANCE.md](../GOVERNANCE.md) already describes.

The **integrator**, the only contributor who updates `main`
([ADR-0150](decisions/0150-work-reaches-main-daily-by-reviewed-pull-request.md)), is the
owner, or the contributor the owner names here for a round. Naming a contributor here
delegates that role.

For the M2 round the owner named the session overseeing M2, working under the owner's account,
integrator: it merges the lanes' reviewed work to `main` once the merge tier passes. It is not a release
delegate; the owner declares M2 rows. A lane owns only the few tracked paths above, so the paths a task
writes beyond them are granted by the owner in that task's contract.

For the M1 completion round the owner named one contributor integrator, working under the
owner's account, and that contributor was the release delegate
[ADR-0167](decisions/0167-the-integrator-declares-m1-rows-as-release-delegate.md) names for
M1 declarations. That delegation ended when M1 was declared held on 2026-10-29
([declaration](declarations/m1.md)).

Run `python scripts/lanes.py` for the report: which rows are ready, which lane owns each,
and what is blocked behind what. Run `python scripts/lanes.py --check` for the gate, which
CI also runs. Run `python scripts/lanes.py --lane <name>` for the tracked files already
inside a lane, and `python scripts/lanes.py --covers <lane> <path>` to ask about one path,
including a file the task will create.

## What this page is not

It is not a lock. A lane's paths bound what a task contract **may** name; the contract, with
its exact paths and recorded digest, is what a review enforces
([CONTRIBUTING.md](../CONTRIBUTING.md#task-boundaries)). A path in no lane is not forbidden,
only ungranted: the owner may name it in one contract, which is how a task creates a file no
prefix covers.

It is not an issue tracker. It has no items of its own, no lifecycle, and no discussion, and
[ADR-0126](decisions/0126-stability-is-earned-in-stages.md) keeps the milestone tables the
work record until publication.

## Lanes

`Owns` lists repository-relative path prefixes, space separated. A prefix ending in `/` is a
directory and matches on segment boundaries; anything else is one file. A lane may **read**
anything; the prefixes bound what it may write.

| Lane | Owns | Rows | Holds | Exit |
| --- | --- | --- | --- | --- |
| capability-runtime | crates/wizc/tests/capabilities.rs crates/wizc/tests/authority.rs crates/wizc/tests/capability_threats.rs | G-070, G-071, G-134 | none | G-070, G-071 and G-134 are held |
| packages | crates/wzi/src/scaffold.rs crates/wzi/src/scaffold/ | G-073, G-074, G-075, G-076 | none | G-073 to G-076 are held |
| foreign | crates/wizc/src/native/ | G-077, G-078, G-079, G-081, G-082, G-083, G-098 | none | Those seven rows are held |
| supervision | evals/backend-artifact-store/ | G-090 | none | G-090 is held |

The capability-model lane retired on 2026-11-09 when G-072 held ([declaration](declarations/m2.md)).
The fuzzing lane retired on 2026-09-22 when G-025 held
([declaration](declarations/m1.md)); `fuzz/`, its runner and its
record returned to the owner. The oracles, spine, runtime-tcb, audit, surface and coverage
lanes retired on 2026-10-29 when M1 was declared held
([declaration](declarations/m1.md)); their paths and the shared
surfaces they held returned to the owner. A launch lane is drawn and not activated: **launch** would
own `docs/launch/` without its two reserved files, `site/src/content/docs/`,
`site/src/pages/` and `README.md`, and work G-123, G-130 and G-131; activating it means
moving those three ids out of the parked table into a lane row. The dated assignments of
each round live in its task contracts and its commits, not here;
a transfer between lanes never declares a roadmap row held.

## Shared surfaces

A surface is a path two lanes would otherwise both write. One lane holds it at a time.
`For` names the row the hold serves, and that row belongs to the holding lane.

A **carve-out** lies inside some lane's prefixes and is subtracted from it; `Held by` cycles
between a lane and `free`. A **loan** lies outside every lane and is granted to one; a
released loan is deleted, because a loan nobody holds changes no grant.

| Surface | Path | Why shared | Held by | For |
| --- | --- | --- | --- | --- |
| manifest-tests | crates/wizc/tests/authority.rs | G-053 qualifies controlled manifest facts while capability-model owns the authority-model tests | free | - |

### Requesting and releasing one

A lane that needs a path outside its own grant stops and asks. It does not widen its own
contract; CONTRIBUTING.md already forbids that. The owner then adds a loan row or sets
`Held by` on a carve-out, adds the surface to the lane's `Holds`, and writes the task
contract. On acceptance the owner sets `Held by` back to `free` or deletes the loan.

A surface that stays held across several tasks is evidence that a boundary is missing. The
answer is a behavior-preserving split so each lane owns a file, not a looser rule.

## Parked ready rows

A ready row is either assigned to a lane or parked here with the reason. Nothing ready is
left unaccounted for.

| Rows | Why parked |
| --- | --- |
| G-029, G-092, G-110 | Standing rows whose M1 stages are declared; each later stage arrives with the row the [later-stages table](../ROADMAP.md#later-stages-of-m1-obligations) names, and none has a lane before one of those starts |
| G-120 | Extending Core before a construct ships is a standing duty of the row that ships it, not a lane of its own |
| G-121 | The theory track takes no lane; G-120's M1 stage gives it the Core it starts from |
| G-136 | The six-reader study needs six independent experienced readers, whom the owner recruits; it is a Gate 2 item under [ADR-0166](decisions/0166-the-reader-study-gates-the-public-preview.md) |
| G-123, G-130, G-131 | Launch copy waits on the content it describes; the launch lane above activates when it does |


The theory track takes no lane. It gates nothing, and its proofs are about artifacts rather than
files to edit.

## Reserved paths

No lane is ever granted these. Each is a record the owner alone changes, so a grant would
contradict the authority that makes it meaningful.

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
