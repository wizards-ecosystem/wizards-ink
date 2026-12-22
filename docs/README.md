# Wizzy documentation map

Use this map to find the document for your task and the file to edit. Language rules,
implementation status, plans, and evidence have separate owners; a short overview links
to them instead of becoming another source of truth.

## Reading paths

| Task | Start here | Continue with |
| --- | --- | --- |
| Evaluate it in ten minutes | [Evaluate Wizzy](evaluate.md) | [STATUS.md](../STATUS.md), [press and evidence](launch/press.md) |
| Write Wizzy | [Writing Wizzy](wizzy.md) | [Specification](spec/README.md), [prelude inventory](spec/prelude-inventory.md) |
| Build and run it | [Installation](../site/src/content/docs/learn/installation.md) | [First project](../site/src/content/docs/learn/first-project.md), [CLI reference](../site/src/content/docs/reference/cli.md) |
| Check what works | [STATUS.md](../STATUS.md) | [Program map](../ROADMAP.md#program-map) for accepted work and sequence |
| Contribute | [CONTRIBUTING.md](../CONTRIBUTING.md) | [Working standards](../AGENTS.md), [governance](../GOVERNANCE.md), then the affected decision and roadmap row |
| Investigate a decision | [Decision index](decisions/README.md) | The record's rationale and revisit conditions; the [declaration page](declarations/m1.md) and the record it links for implementation evidence |
| Execute a milestone | [Program map](../ROADMAP.md#program-map) | Its acceptance rows, [decision points](../ROADMAP.md#decision-points), declarations ([M0](declarations/m0.md), [M1](declarations/m1.md), [M2](declarations/m2.md)), and [release gates](launch/readiness.md) |
| Review evidence | [M1 declaration](declarations/m1.md) | Each page identifies a declaration and links its record at the [evidence tag](https://github.com/wizards-ecosystem/wizards-ink/tree/evidence-2026-11) that keeps the records |
| Write documentation or public copy | [Writing guide](writing.md) | [Claims matrix](launch/claims.md), [positioning](launch/positioning.md), then the canonical owner below |

## Why these files are separate

Keep a document when it owns a distinct rule, procedure, evidence record, or entry point.
Use links for shared background. The root files serve these different needs:

| Files | Purpose and retention |
| --- | --- |
| [README.md](../README.md) | The gateway: the thesis sentence, one tested program, install and run, and links; its status lines point at STATUS.md |
| [LICENSE-MIT](../LICENSE-MIT), [LICENSE-APACHE](../LICENSE-APACHE) | The two license choices; keep both full texts unchanged |
| [NOTICE](../NOTICE) | Distribution attribution; ADR-0141 requires it and both license texts in every crate, byte-identical to the root copies |
| [THIRD-PARTY.md](../THIRD-PARTY.md) | What is copied or derived from others and its licences, what a built program must carry, and how the release notices file is generated |
| [TRADEMARK.md](../TRADEMARK.md) | Permissions for names and logo, separate from copyright licensing |
| [CONTRIBUTING.md](../CONTRIBUTING.md) | Setup, submission, review, decision-record mechanics, and DCO sign-off |
| [GOVERNANCE.md](../GOVERNANCE.md) | Who decides, delegates, resolves conflicts, and releases |
| [SUPPORT.md](../SUPPORT.md) | Ordinary problem reports and help; a short entry point to the contribution process |
| [SECURITY.md](../SECURITY.md) | Private vulnerability reporting and the boundary of current support commitments |
| [STATUS.md](../STATUS.md), [ROADMAP.md](../ROADMAP.md) | Current evidence and limitations versus future sequence and acceptance |
| [AGENTS.md](../AGENTS.md), [CLAUDE.md](../CLAUDE.md) | Shared contributor instructions and a tool-specific import of that single source |

Crate READMEs explain each package in its distribution. Directory READMEs explain local
workflows or index their contents. The [site README](../site/README.md) owns local site
builds; the [operations runbook](launch/site-operations.md) owns deployment. The site's
[license page](../site/src/content/docs/project/license.md) is navigation and explanation,
not another license text.

Do not add a second license overview, status log, or contribution manual. Public conduct,
moderation, and support commitments remain the
[Gate 2 checklist's](launch/readiness.md#contributor-and-community-readiness) responsibility;
placeholder policies would not satisfy it.

## Who owns which fact

A fact has one owner. Every other page links to the owner, stages a copy of it,
or teaches around it without restating it.

| Fact | Owner | Everyone else |
| --- | --- | --- |
| The thesis, why its parts belong together, the bet, identity, goals, non-goals, the identity register, the subtraction rubric | [vision.md](vision.md) | The README quotes the thesis sentence byte for byte; positioning and the site link it |
| What a program means | [spec/](spec/README.md) | Design pages give rationale and yield to the chapter where they differ |
| How to write Wizzy correctly and idiomatically | [wizzy.md](wizzy.md) | It yields to the spec where they differ, and includes its samples from corpus files by path; the skill's `language.md`, the site's language tour page, its Markdown twin and `llms-small.txt` are generated from it |
| Why a choice was made, what it rejected, what would reopen it | [decisions/](decisions/README.md) | A record is never edited into a contradictory meaning; a new record supersedes it |
| How the architecture works and how features interact | [design/](design/) and [design/interactions.md](design/interactions.md) | Teaching pages may explain a mechanism; they may not carry an implementation status |
| The typed calculus and the evidence vocabulary | [formal/core.md](formal/core.md), [design/formal.md](design/formal.md) | The seven evidence classes are defined once, in design/formal.md |
| What holds in this tree and its limitations | [STATUS.md](../STATUS.md) | The site stages its status block; no other page restates a status |
| What is planned, in what order, with what acceptance | [ROADMAP.md](../ROADMAP.md) | A study may propose; only a roadmap row schedules, and only the owner adds or moves one |
| Who the integrator is, which paths only the owner changes, and why a ready row is parked | [lanes.md](lanes.md) | ROADMAP owns the rows and their acceptance; a task's request owns its exact paths; no other page restates an assignment |
| What a milestone declaration bound | The record the milestone's page in [declarations/](declarations/m1.md) links at its tag | The roadmap row's `Status` column carries the held marker and its Acceptance links the page, which binds nothing itself |
| Measured performance and scale | [benchmarks/memory/RESULTS.md](../benchmarks/memory/RESULTS.md) and [benchmarks/scale/RESULTS.md](../benchmarks/scale/RESULTS.md) | STATUS keeps one summary; every other surface links rather than quoting rows |
| What may be said publicly and with which caveat | [launch/claims.md](launch/claims.md) | Every public surface is reviewed against its forbidden list |
| Release gates and their checklists | [launch/readiness.md](launch/readiness.md) | ROADMAP names the gate each milestone closes |
| Evidence: studies, implementation records, audits and raw runs | The annotated tag [`evidence-2026-11`](https://github.com/wizards-ecosystem/wizards-ink/tree/evidence-2026-11) | Outside the tree under [ADR-0174](decisions/0174-evidence-lives-outside-the-tree-and-a-declaration-is-a-page-plus-a-tag.md); a record's date is the state it examined, never a current claim |
| License terms and attribution | [LICENSE-MIT](../LICENSE-MIT), [LICENSE-APACHE](../LICENSE-APACHE), [NOTICE](../NOTICE) | Summaries link to the full texts; crate distribution copies remain byte-identical |
| Names and logo permissions | [TRADEMARK.md](../TRADEMARK.md) | README and site explanations link to this policy |
| Contribution and decision authority | [CONTRIBUTING.md](../CONTRIBUTING.md), [GOVERNANCE.md](../GOVERNANCE.md) | Support and community pages route readers to the relevant procedure |
| Site builds and external operations | [site/README.md](../site/README.md), [launch/site-operations.md](launch/site-operations.md) | Build instructions and account/deployment procedures each have one home |
| How documentation is written and reviewed | [writing.md](writing.md) | AGENTS.md and CONTRIBUTING.md point at it; no other file restates its rules |

## Lifecycle labels

**Law.** Accepted records and the specification. Changed only by supersession.

**Design.** Decided architecture. Corrected to match law when the two disagree.

**Current state.** STATUS.md. Changed whenever the tree changes.

**Plan.** ROADMAP.md, docs/lanes.md, and the readiness gates. Changed by an owner
decision, never by drift.

**Evidence.** Studies, measurements and raw runs live outside the tree and are reached by an
annotated tag. A [declaration page](declarations/m1.md) identifies the revision, date, declarer and
record behind a held row, and the record carries the limitations. The tree keeps no log of work.

**View.** The site, the README's copied blocks, the agent skill's generated reference, and
the machine-readable exports. Regenerated, never edited by hand.

## Changing a fact

1. Find the owner in the table above. If two files seem to own the same fact, the one in
   the table does; the other is a copy to remove or a link to restore.
2. If the fact is a decision, do not edit the record. Write the superseding or
   amending record
   ([CONTRIBUTING.md](../CONTRIBUTING.md#how-decisions-get-made),
   [GOVERNANCE.md](../GOVERNANCE.md#supersession)) and update the decision index, the
   affected spec chapter and design pages, and the roadmap row in the same
   change.
3. If the fact is current state, change STATUS.md, then the acceptance
   or evidence the roadmap row names, and the readiness box and claims row when a gate or a
   public claim moves. If the change makes a roadmap row held, set its `Status` cell in the
   same change.
4. Regenerate the views (`node scripts/generate_agent_reference.mjs` for the agent
   reference). Links, the CLI reference and the views are reviewed against the code after a
   milestone or release, not checked per change.
5. Do not open a new audit, handoff, or plan file for a change. Evidence goes to the bundle
   outside the tree, and narrative goes to the commit or pull request.

## What is not documentation

`examples/future/` holds design sketches that only have to lex; `examples/v0.1/`,
`examples/v0.2/`, `examples/v0.3/`, and `examples/site/` are the gated acceptance
programs. `generated/` holds evidence populations.
`evals/` holds the audit suite and the release rehearsal, and it fixes nothing.
