# M1 completion handoff, 2026-10-11

> **Archived 2026-10-17.** A closed handoff, kept for the trail. Its sequencing question
> was answered by the completion round recorded in
> [m1-surface-completion-2026-10-15.md](../m1-surface-completion-2026-10-15.md), and its
> next steps describe the state it examined, not live instructions; the facts it settled
> are owned by the records it names, by [STATUS.md](../../../STATUS.md) and by the
> [roadmap](../../../ROADMAP.md). Start from the [documentation map](../../README.md).

Resume M1 with the owner by resolving the implementation-sequencing question below,
then completing the remaining language features and their qualification. The private
progress release is published, but substantial M1 implementation remains unfinished.
This handoff records the conversation after publication; it is not approval to change
prerequisites or a declaration that M1 holds.

**Lifecycle: proposal.** The owner requested this handoff for a future session. The
sequencing amendment was proposed, but the owner has not accepted or rejected it.
Asking to preserve the proposal does not approve it. Read later owner instructions
before asking again: a subsequent explicit answer supersedes this pending disposition.

[STATUS.md](../../../STATUS.md) owns current implementation status;
[ROADMAP.md](../../../ROADMAP.md#m1-foundation-repair-and-the-final-pre-baseline-surface) owns acceptance and dependencies.
This is a dated resume point, not a second status register. The original M1 planning
base is `d292e02220bb6b934e3df99b582cf6526818cd25`; the published progress source is
`ac0cb11001894e5d61f9609517cdb9b2a04ec501`. Do not reset old task contracts to the
progress commit. New delivery stages need their own original base and exact scope.

## What the owner wants

The objective remains a polished, fully implemented and qualified M1 before broader
library and package work, including the standard-library support M1 itself requires.
The [delivery mapping](../../decisions/0155-milestone-evidence-follows-delivery-stages.md)
keeps foreign integration, packages, broader libraries and production self-hosting in
their later milestones. Eventual self-hosting remains an architectural goal.

The owner's design preferences are simple, clean syntax; one ordinary mechanism per
job; familiar engineering conventions where alternatives are otherwise equivalent;
and research-informed compiler sophistication supported by programs and measurements.
Do not reopen accepted syntax merely to appear novel. Do not describe a cited paper's
proof or performance as a Wizzy result.

The owner requested at least three Sol implementation agents plus an overseeing
integrator, with independent work ownership. They also authorized private GitHub
publication and consolidation of existing branches. They explicitly withheld public
launch. The latest instructions defer quiet-host measurements and exclude further
coordination with the other session working on Bedrock. No stopping or messaging that
project is authorized by this handoff.

The owner asked why M1 was unfinished after the progress release. The assistant's
answer was that substantial features remained unimplemented and that the dependency
bottleneck should have been surfaced earlier. Missing readers and measurements must
not be used as an unexplained reason to stop all independent engineering work.

## What was completed at the release checkpoint

The [private progress release](https://github.com/wizards-ecosystem/wizards-ink/releases/tag/progress-2026-10-11)
publishes source and evidence under
[ADR-0160](../../decisions/0160-private-progress-snapshots-preserve-incubation.md).
It is a prerelease, excluded from Latest, and creates no compatibility baseline or
supported-toolchain claim. The repository remains private.

At the terminal publication check, all 31 participating pull requests were merged,
only `main` remained among local and remote branches, and the main checkout was clean
at `ac0cb11001894e5d61f9609517cdb9b2a04ec501`. Recovery archives preserve the retired
refs and experimental worktree changes. Preserved experiments and deliberate negative
controls are not additional production changes to merge blindly.

The [progress record](../progress-release-2026-10-11.md) describes the delivered interface
crucibles, authority queries, runtime observations, fault matrices, backend-shaped
program, native collection repair and algorithm comparisons. The
[76-solution record](../cross-family76-qualification-2026-10-11.md) preserves all 150
catalogue dispositions and the comparison evidence; remaining library and human-study
obligations are separate.

The release manifest binds the nine ordinary merge obligations to the published
source through five passing original commands and four passing continuation commands.
The original Python invocation failed because the launcher's temporary directory was
inside a Git worktree; correcting that isolation allowed the failed and unrun commands
to complete. The original failure remains preserved. This is an explicit composition,
not a rewritten successful original invocation.

All six release assets were downloaded and their hashes verified before publication.
A Windows GNU executable package was also built and checked locally through 14 commands,
including abnormal CLI exits. Its executable archive was not uploaded; redistribution
and supported-platform qualification remain outstanding. Read the release manifest for
test counts, tool identities, asset hashes and the limits of historical evidence.

## What “gated” means here

A **start dependency** prevents implementation of a row until its prerequisite is
declared `held`. A **hold dependency** permits implementation but prevents the final
held declaration until the prerequisite holds. `Held` means accepted on the required
evidence, not merely implemented or passing ordinary tests.

[ADR-0149](../../decisions/0149-a-row-starts-on-its-design-and-holds-on-its-evidence.md)
defines the distinction: an unmarked dependency is a start dependency; a dependency
marked `(hold)` gates declaration only. It allowed interfaces, G-046, to start before
foundation hardening finished, while retaining this rule:

> G-046 stays the first item of the surface batch, because every other batch row keeps its start edge on G-046.

The resulting bottleneck at this checkpoint is:

1. G-023, G-024, G-026 and G-028 remain open for their remaining qualification and
   declarations. Existing component implementations and historical passes do not
   settle those complete obligations.
2. G-046 has an implementation and eight interface crucibles, but cannot be declared
   held before its foundation hold dependencies qualify.
3. Fourteen dependent feature rows cannot start while their G-046 start dependency
   remains open. G-031 prefix tooling separately has a start dependency on G-028.

This is partly a sequencing policy, not evidence that every dependent feature lacks
a usable prerequisite implementation. It still binds until the owner changes it.
The approved M1 plan and ADR-0155 preserved these prerequisites; neither the progress
release nor this handoff silently changes them.

## Decision to work through with the owner

**Pending recommendation:** permit implementation against reviewed, working prerequisite
contracts while keeping their foundation qualification as a condition of final
acceptance. Preserve genuine implementation dependencies and all acceptance clauses.

The concrete discussion scope is:

| Dependency | Proposed treatment | Evidence needed before changing it |
| --- | --- | --- |
| G-046 in G-040 through G-045 | Consider changing the interface edge from start to hold for each of the six D17 rows | Identify the interface behavior each feature uses and confirm its contract and applicable tests are implemented and independently reviewed |
| G-046 in G-047 through G-052 | The same review for callable rows, integer domains, Bytes, raw floats, Transfer and send costs | Identify actual type, conformance, effect and execution dependencies; preserve any edge whose required implementation is still missing |
| G-046 in G-056 and G-057 | The same review for library/API completion and error conversion | Confirm the required interface dispatch and conformance behavior, including ownership and abnormal exits |
| G-028 in G-031 | Review separately; do not assume approval of the interface changes opens prefix tooling | Confirm the required incremental query, revision, cancellation and publication contracts; retain scale and paired-latency acceptance |

If the owner approves this direction, prepare the precise edge-by-edge justification
and a superseding ADR through the existing decision process. Update the roadmap,
lane registry and affected consistency tests together only for the accepted changes.
Do not introduce a second readiness mechanism, mark a prerequisite held prematurely,
lower a threshold, or discard evidence to make a dependent task appear ready.

If the owner retains the current sequence, continue the remaining foundation work
and preparation that is already permitted. Explain exactly which evidence or owner
declaration opens the next stage. Do not repeatedly describe every task as “gated”
without naming its dependency and the work that remains possible.

Suggested opening question for the next session, unless already answered:

> Do you want to retain the current foundation-first start rules, or approve an
> edge-by-edge amendment that permits implementation against reviewed interface and
> query contracts while preserving every final M1 qualification requirement?

No additional syntax choice was awaiting the owner when this handoff was requested.

G-030 executable study snippets and answer-key implementation also wait for G-055.
Provisional topic and instrument research remains preparation only. The proposed
interface/query amendment does not change that study dependency.

## Remaining work to turn into delivery stages

This table maps the unfinished work discussed with the owner to the canonical
[M1 stages](../../../ROADMAP.md#m1-delivery-stages). It proposes no new acceptance.
Refresh the clause inventory against the next session's source before assigning work.

| Area | Work still to complete | Acceptance that must remain |
| --- | --- | --- |
| Foundation and interface closure | Finish the combined semantic-validation review; obtain applicable memory/retention and unsafe-runtime evidence; qualify current compiler scale; prepare eligible owner batch declarations | Independent wrong-transform controls, bounded failure behavior, current source applicability, accepted Tier A thresholds; Tier B remains a separate Foundation Baseline obligation |
| Systems numerics and Bytes | Complete integer widths, contextual exact literals, arithmetic families, bit operations, raw floats, contiguous byte storage, COW slices and supported byte I/O | Independent boundary expectations, signed minima and unsigned maxima, exact conversions, NaN/bit rules, aliasing and cleanup, backend attribution and visible costs |
| Callable rows | Track invocation authority, captured authority and cleanup through stored functions, returns, joins and generic containers | Capture-polymorphic callbacks; conservative unknown facts; paired safe/unsafe programs through two generic layers and a module boundary |
| Six D17 improvements | Two-phase inout, optional import aliases, conditional patterns, labeled variants, struct updates and ordering chains | Joint parser, formatter, checker, ownership, abnormal-exit, naming, diagnostic and corpus agreement |
| JSON and conversion | Ordinary Wizzy std.json, an immediately consumed standard-source registry, checked private derived codecs and ConvertsTo propagation | Recursive/generic types, nested optionals, wide integers and bytes; coherent conversion on Err only, authority-free behavior and one ownership transfer |
| Transfer and costs | Type-derived crossing behavior, atomic resource handoff, consumable linear task results and move/copy/promote reporting | Independent sender-owned, in-flight, receiver-owned and retired model; fault injection at applicable transitions; unique/aliased value-equivalent twins |
| Queries and explanations | Prefix typability and position-sensitive ownership, cleanup, authority and suspension context; complete the remaining tooling acceptance | Revision-bound witnesses or sound negative arguments; explicit unknowns and typed refusal; shared catalogue and paired latency qualification |
| Library programs and rehearsal | Close demonstrated API gaps, integrate the remaining features into compiler and backend-shaped programs, and retain applicable rehearsal evidence | Preserve the existing 76 comparisons and all 150 dispositions; distinguish delivered components from complete program acceptance |
| Study and final acceptance | Finish 16 executable snippet keys after feature completion, collect six independent readers' results, repair material confusion and assemble the final packet | No simulated participants; follow-up on the accepted misconception thresholds; owner declaration only after complete evidence |

The final packet still needs a clean candidate, pinned tools, clause-to-code/test/evidence
mapping, immutable contracts and cumulative reviews, ordinary and applicable unattended
qualification, backend and measurement limits, completed program and human-study results,
and reconciled specification, Core, interaction and documentation records.

## What needs the owner and what remains agent work

| Item | Owner involvement | Agent responsibility |
| --- | --- | --- |
| Sequencing amendment | Decide the pending direction and accept any precise ADR changes | Inspect dependency contracts, prepare the narrow proposal, show consequences and maintain existing law until accepted |
| Unattended qualification | Supply access or a machine only if an actual access limitation is found | Locate and validate reports, prepare or repair the existing runner setup, fix demonstrated failures and consume retained results; obey the prohibition on launching, waiting on or polling nightly jobs inside a task |
| Quiet measurements | Eventually arrange a quiet host or dedicated runner if needed | Prepare pinned runs and coordinate a bounded window; continue independent implementation meanwhile, without contacting or stopping Bedrock |
| Human study | Arrange six independent experienced programmers; none were available at the checkpoint | Finish executable keys, prepare materials, collect genuine results when participants exist, analyze disagreement and implement required repairs |
| Final M1 declaration | Review and accept the completed batch and milestone packet | Complete and review the work first; present concrete evidence rather than asking the owner to approve incomplete claims |

The owner should not have to choose routine syntax again, locate every log, run ordinary
checks manually, or perform compiler implementation. Missing readers block final study
acceptance; they do not themselves prevent code or study-material preparation.

## Parallel work after readiness is resolved

Retain the requested three Sol contributors and overseeing integrator. This is the
proposed division of responsibility, not a new grant of files; the
[lane registry](../../lanes.md) and each immutable task contract own the actual scope.

| Contributor | Main responsibility | Handoffs |
| --- | --- | --- |
| Sol A | Source syntax, AST, lowering, formatting, naming, ordinary library source and acceptance programs | Produce reviewed source representations and examples before dependent consumers integrate |
| Sol B | Types, checking, conformance, effects, linearity, standard-source loading and query producers/frontends | Own semantic and call-summary contracts; expose complete revision-bound facts to consumers |
| Sol C | Runtime values, bytecode, validation, VM/tree/native execution, transfer, instrumentation and independent references | Consume admitted representations; retain independent expectations and abnormal-exit evidence |
| Integrator | Contracts, shared-surface coordination, combined docs, research assumptions, cumulative review and qualification assembly | Resolve ownership before edits, rotate independent reviews, integrate complete reviewed stages and prepare owner decisions |

AST, semantic types, bytecode declarations and runtime values each have one writer.
Use separate worktrees, branches and build directories. Keep root as the coordinated
build/publication launcher under the existing resource arrangement until explicitly
rescheduled. Quiet measurements do not run alongside builds. During producer handoffs,
other contributors can prepare independent references, fixtures, programs and reviews.

Suggested rounds are foundation/readiness, representation, language completion,
ownership/tooling, then program and human qualification. Exact stage objectives,
original bases, allowed paths, acceptance and contract digests are recorded before work.

## Preserve settled designs and research limits

The latest M1 plan already settled the ordinary spellings. In particular, keep
base-first `Type(..base, field: replacement)` updates, contextual exact numeric
literals without suffixes, no implicit conversion between typed numeric values,
the accepted bit precedence, finite Float alongside explicit raw floats, one
authority-free ConvertsTo interface, existing uses syntax for callable rows,
type-derived transfer without move-wrapper syntax, and one canonical formatter layout.

Keep JSON's single default encoding, exact integer values, byte arrays for Bytes and
type-dependent tags only for ambiguous optional layers. Aliases do not manufacture
conformance ownership. Canonical decisions remain
[ADR-0156](../../decisions/0156-struct-updates-start-with-the-base.md),
[ADR-0157](../../decisions/0157-numeric-domains-preserve-their-values.md),
[ADR-0158](../../decisions/0158-a-local-interface-argument-owns-its-conformance.md),
[ADR-0159](../../decisions/0159-json-preserves-optional-states.md) and their cited
predecessors. A real failing program may justify supersession through the ADR process.

Read the [frontier alignment review](../frontier-alignment-2026-10-11.md) before choosing
algorithms. It separates the inspected System Capless and typed-hole work, automatic
borrowing research and translation-validation precedents from Wizzy's own evidence.
Some inspection was limited to selected sections or an abstract; no research artifact
was executed by that review. Inspect the actual assumptions and relevant artifact before
adopting an algorithm. Prefer fewer concepts and interactions when designs otherwise
meet the same contract. Research ambition alone does not qualify a feature.

## Evidence and recovery entry points

The release's `release-manifest.json` and `SHA256SUMS` are the portable starting point.
They describe archive membership and omissions; the attached evidence is not a complete
transitive replay archive. Larger historical populations and some raw records remain
local. These local paths are repository-relative and may be absent in another checkout:

| Path | Use |
| --- | --- |
| `build/m1-20261010/reports/integrator/acceptance-inventory.json` | Terminal progress publication and earlier stage history; older nested entries are historical, not automatically the latest disposition |
| `build/m1-20261010/contracts/` and `build/overseer-m1-20261009/contracts/` | Original stage objectives, bases, allowed paths and acceptance; retain rather than reconstruct them from diffs |
| `build/m1-20261010/reports/release-cleanup/release-assets-ac0cb110/` | The exact six frozen release assets and manifest |
| `build/m1-20261010/reports/release-cleanup/release-publication-continuation-v2/receipt.json` | Completed publication receipt; SHA-256 `7ad0fe30c26b6e771713d260fa644f0204cd0dbbc280f3ec806b731e6ea84a0c` |
| `build/m1-20261010/reports/release-cleanup/semantics/release-publication-terminal-v2-independent-review.json` | Independent terminal review; SHA-256 `d173ece152628aa131b4d16493107442f4cd64acceb2aa2a99468131efe6f85c` |
| `build/m1-20261010/reports/release-cleanup/semantics/merge-qualification-assessment.json` | Explicit original/continuation composition; SHA-256 `04df0c9b0d4ad8bb9f1afe4a0d8bbdfd1d4e885ac4f890e0db2cf2d02b908b76` |
| `build/m1-20261010/reports/release-cleanup/branch-retirement/` | Ref inventory, recovery bundle, preserved dirty-worktree archive and actual retirement receipt |
| `build/m1-20261010/reports/progress-candidate-windowsgnu/` | Local experimental package, 14-command execution record and evidence; not a supported or distributed binary |
| `build/m1-20261010/reports/integrator/hosted-qualification-applicability.json` | Retained-report search: historical memory/ASan evidence was recovered, but no applicable current WSL memory/Miri/ASan qualification was located |
| `build/m1-20261010/reports/integrator/reader-study-preparation.json` | Procedure and 16-topic preparation only; zero frozen executable keys and zero participants/results at the checkpoint |

Preserve both stopped publication attempts. The first created the tag and six-asset
draft successfully, then failed to find the draft through the tag endpoint. The next
found the correct release ID but compared a newline-normalized local string with the
unchanged CRLF notes. The final continuation verified exact note bytes, downloaded the
same assets and published the same release ID. Do not rerun those publishers, replace
the release assets or relabel the stopped records as passes.

If a future environment lacks local evidence, recover what the private release retains
and report the remaining absence. Do not infer a missing report passed. Current measured
paths changed after the historical Tier A run; its old timings are not a current pass.
No human responses or supported-toolchain acceptance can be inferred from the release.

## First actions in the next session

1. Read this handoff, later owner replies, AGENTS.md, the current status/roadmap, ADR-0149,
   ADR-0155, the lane registry and the original contracts of any stage being resumed.
   Inspect the actual branch, worktree and dirty state; do not assume the release
   checkpoint is still the current tree or discard preserved experimental files.
2. Resolve the pending sequencing direction with the owner. Do not treat this handoff
   request as approval. If approved, complete the precise dependency review and accepted
   governing-record update before starting newly permitted features.
3. Refresh each relevant acceptance clause as implemented, tested, awaiting applicable
   qualification, awaiting an owner decision, or missing implementation. These are
   explanatory inventory categories, not new roadmap statuses. Name ready independent
   work and assign bounded stages to the three contributors.
4. Take the next complete source/checker/runtime slice through acceptance programs,
   independent review and affected documentation. Preserve producer order and single
   ownership of shared representations; do not rebuild working subsystems solely
   because their broader row remains open.
5. Use the existing writing, commit and merge tiers. A result binds its source and tools;
   reuse unchanged passing checks only with justified applicability. Keep failed
   invocations and run only the failed or newly required checks after a correction.
   Consume unattended results through the existing process rather than running or
   polling nightly jobs inside the task.
6. Prepare final study snippets once the relevant features exist and G-030's G-055
   start dependency is satisfied, then work with the owner to obtain real readers.
   Present the owner with the completed declaration
   packet only when implementation, qualification and study acceptance actually hold.

Keep progress reports concrete: identify what shipped, what remains code work, what
awaits external evidence and the next owner decision. A progress release is a checkpoint
on the original M1 objective, not its completion.
