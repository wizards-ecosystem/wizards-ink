# Worktree reconciliation, 2026-09-05

> **Archived 2026-09-06.** A historical handoff, kept for the trail. Its findings, schedules and next
> steps describe the state it examined and are not live instructions; the facts it settled
> are owned by the records it names, by [STATUS.md](../../../STATUS.md) and by the
> [roadmap](../../../ROADMAP.md). Start from the [documentation map](../../README.md).

The obsolete-worktree cleanup is complete: only `wizards-ink` and the active
`wizards-ink-g027-runtime` checkout remain. Eighteen obsolete folders, fifteen
local component branches and seven remote component/dependency branches were
retired after exact evidence retention. The [completed retirement record](#completed-obsolete-worktree-retirement)
below distinguishes that result from the original dated inventories.

The owner asked what the `wizards-ink-*` folders in Documents contain and whether
they must all be merged. They are Git worktrees: separate working directories for
branches or detached checkpoints in this repository. The main working directory
is `wizards-ink`. Reconciliation follows commits, source changes and unique evidence;
copying whole directories would overwrite later changes and import test variants.

At main `f5da982e2f6def40273c5d3a704ab78b1b3710b4`, Git registered the main checkout
and the following 18 sibling worktrees. This is a dated inventory, not a permanent
directory layout or an assertion that cleanup has finished.

| Folder after the `wizards-ink-` prefix | Purpose | Disposition at this checkpoint |
| --- | --- | --- |
| `checker-ownership` | Checker obligation ownership | Accepted work integrated; review remaining evidence before retirement |
| `codex-v004` | Earlier audit, benchmark and CI/release changes | All ten changed-file intents adopted or superseded; preserve the dated reconciliation |
| `foundation-checkpoint2` | Earlier combined Foundation checkpoint | Integrated; retain any unique evidence |
| `g022-exclusivity` | Checker exclusivity owner | Integrated; retain any unique evidence |
| `g022-holefits` | Hole-fit and speculative-query work | Integrated; retain any unique evidence |
| `g022-patterns` | Pattern operation owner and binding repair | Integrated; preserve the isolated commit in final history |
| `g022-patterns-phase1-evidence` | Detached intermediate pattern comparison | Preserve evidence; its intermediate overlay is not final implementation |
| `g022-probes` | Probe and recovery owners | Integrated; preserve the isolated commit required by archived Git verification |
| `g022-probes-baseline` | Detached comparison baseline | Preserve evidence; no new implementation to import |
| `g023-bytecode-validator` | Structural validation around ownership optimization | Integrated with its component evidence |
| `g023-core-oracle` | Independent Core expectations | Integrated with its component evidence |
| `g023-core-oracle-sensitivity` | Ordinary semantic test of whether the oracle detects a wrong lowering rule | Preserve evidence; deliberately altered semantics must not become product source |
| `g023-memory-oracle` | Independent ownership-pass expectations | Integrated at this checkpoint with its component and combined evidence |
| `g024-atomic-edits` | Transactional Session and editor-service preparation/publication | Active review and feature-path correction; combined integration remains pending |
| `g027-contract` | Owner-accepted execution-budget contract and coordinated language-law amendments | Active documentation work; runtime implementation remains pending |
| `runtime-owner-bounds` | Runtime ownership and lexical Copy-bound repairs | Integrated; retain any unique evidence |
| `salsa028` | Salsa 0.28.2 dependency and required query API migration | Independently reviewed; combined editor integration remains pending |
| `ty-drop` | Iterative destruction of compiler types | Integrated; preserve the original isolated commit and distinguish preliminary drafts |

The [retained consolidation archive](../artifacts/prelaunch-consolidation-7ae3565/README.md)
contains the earlier source dispositions and exact identities. Its initial inventory
had 16 worktrees including the main directory; subsequent editor, dependency and
contract checkouts explain the later count. The original snapshots retain their
capture times and are not relabeled as this checkpoint.

Three isolated implementation commits still need deliberate history reconciliation:
Ty destruction at `11a7c1fff5843958040284bb2589eafb89f6cfa3`, patterns at
`056b71c70a6c3a9e16afa5b1300d569c4a00b884`, and probes at
`d77e508ef8f2fbda79ffa7e744e349696a9b6c5c`. Their accepted implementation is already
in the main tree. A later reconciliation merge must preserve that reviewed tree
while making these original commits reachable; replaying their old source trees
would conflict with newer owners. The separate dependency PR receives its own
reviewed migration disposition.

Before removing a worktree, retain uncovered source and evidence, verify the
accepted integration, preserve required objects in pushed history, and refresh its
actual status. Build products need identity records, not copies in Git. Detached
baselines and sensitivity experiments need evidence retention, not source merging.
After removal, check local and remote refs and PRs again. The owner's requested
clean main state remains part of the [Foundation scope](../foundation-preparation-2026-09-04.md#authorized-scope).
This inventory performs no deletion, baseline declaration or publication.

## Subsequent evidence retention

Checkpoint `dfeb4613b1bfa486b9a3baacd181b81807eb5665` integrated the reviewed editor
and Salsa source and committed the consolidation archive referenced above. Its
[editor-publication record](../editor-publication-2026-09-05.md) binds the combined tests.
The table remains the original disposition at `f5da982`.

The [folder-evidence archive](../artifacts/prelaunch-folder-retention-2026-09-05/README.md)
preserves all 113 files from three subsequent static disposition packets, including
71 retained original-path records. Its portable verifier checks the packet inventories;
repository verification additionally checks 597 external archive files and fixed Git
joins. Root compared every retained member with its original bytes. No original
compiler, benchmark, guest or sensitivity helper was executed during those checks.

The packets retain their historical anchor and pending-reference labels. The ten
`codex-v004` overlay copies that were pending there are now in the consolidation archive
committed at `dfeb461`; that later fact does not rewrite their earlier observations.
Timing executable identities and limitations survive without adding binaries to Git.
Discarding those binaries later gives up exact replay with their old bytes, while
retained archive verification remains available.

The three isolated implementation commits named above still require reachable pushed
history before their refs can be retired. This retention step removes no worktree and
does not certify the final branch, PR or directory cleanup.

## Subsequent G-027 runtime worktree

The accepted-law checkpoint `03bca09aee95b72016fd1c1475e0625a6cf99fe7` is the base
of `wizards-ink-g027-runtime`, branch `codex/g027-runtime`. This additional shared
implementation checkout brings the observed registered total to **19 sibling worktrees
plus the main directory: 20**. The earlier 16- and 19-directory inventories retain their
original dates and populations.

The [G-027 implementation record](../guest-depth-runtime-2026-09-05.md) describes its active
runtime, CLI, replay, native-continuation and acceptance work. Its uncommitted source and
development evidence must remain available until the final source is independently
reviewed, validated, integrated and retained. Scoped passing tests do not complete that
handoff. This update removes no folder, merges no branch, retires no reference and changes
none of the preservation obligations above.

## Live inventory after the runtime controls

A read-only inventory on 2026-09-05, with main still at `03bca09`, matches all
19 sibling directories to Git's 20 registered worktrees. The active runtime
checkout has the pending implementation. The other accepted source work is
integrated or superseded, including the editor/Salsa and G-027 law work that was
still pending in the original table. The detached pattern, probe-baseline and
Core-sensitivity directories remain comparison evidence, with no final source
merge to perform.

Only the original Ty, pattern and probe branches have commits absent from main's
ancestry: one each, at the three exact commit IDs above. Their accepted source
already exists in main; history reconciliation must retain those original objects
without restoring their older trees. Dirty entries in older directories include
retained source overlays and evidence helpers, so a dirty count alone does not
identify unfinished implementation.

`target/g027-worktree-readback-2026-09-05/inventory.json` retains each path, branch,
HEAD, ahead/behind counts and status at this observation. The main checkout's
untracked `ecosystem_todo.md` is owner work and remains untouched. The final cleanup
still requires verified runtime integration, durable retention of uncovered
evidence, reachable pushed history, and a fresh local/remote ref and PR review.
No folder or ref is removed by this inventory.

## Retention before obsolete-folder retirement

Source checkpoint `583a4a28b2727171e64afbf9bd16c7263eb8cb4c` completed the G-027
implementation and recorded its local gates. The subsequent history-only merge
`1cfabc219910fc4018c60b3183c3614e3ea57eeb` retained the three original Ty, pattern
and probe commits without changing that reviewed tree. Both are in local main
and the private preparation branch. The earlier pending-history observations
above keep their original scope; that preservation requirement is now satisfied.

The [final retirement archive](../artifacts/prelaunch-retirement-2026-09-05/README.md)
retains a fresh audit of the 18 obsolete worktrees and the eleven intermediate
contract records it found still uncovered. Its verifier checks all 25 payloads
and 1,753 joins to already retained source and evidence. Every obsolete worktree
HEAD is an ancestor of the preparation checkpoint. The deliberate comparison
overlays remain evidence, and the audit records which disposable binaries lose
exact-byte replay when their folders are removed.

The [ref disposition and checkpoint gate](../artifacts/prelaunch-ref-retirement-2026-09-05/README.md)
preserve the exact branch/PR observations, the superseded dependency PR source,
and the required Rust checks for this documentation/evidence checkpoint.
Those checks cover the existing 1,608 compiler inputs at `1cfabc2`: formatting
and all-target Clippy pass; 1,595 tests pass, with zero failures and three existing
ignored tests across 74 summaries. They do not cover the new G-024 implementation
being developed in the remaining active worktree or concurrent branding work.

The retirement set is the 18 obsolete folders in that audit, 15 local component
branches and six corresponding remote component branches. The separate Salsa
dependency PR and its remote branch have a recorded supersession disposition.
Local main, the active `wizards-ink-g027-runtime` checkout, remote main, the private
preparation branch and draft PR 10 remain. Durable retention and a fresh exact
status/content check precede the actual removal. No repository visibility,
publication or milestone declaration is part of this cleanup.

## Completed obsolete-worktree retirement

Retention checkpoint `bba403ba818f27cb7bbb2623b2a74314b608fd92` is in local main
and the private preparation branch. Its second parent preserves the superseded
Salsa dependency commit `dcf65dcbad020eeed1442335d6f117dc6b8fac22`; its compiler
source is unchanged from `1cfabc2`. Both retention archives were verified against
the committed bytes and pushed history before any obsolete folder was removed.

The [execution archive](../artifacts/prelaunch-retirement-execution-2026-09-05/README.md)
retains a fresh check immediately before each of the eighteen removals, including
all 1,769 noncache records. Every named directory stayed within the explicit
Documents allowlist. The readback confirms that only main and the active compiler
worktree remain. Required source, original commits and unique task evidence survive
in the preparation history and archives; disposable build products follow the
recorded exact-binary-replay limitation.

Fifteen local branches and seven remote branches were retired at their recorded
heads. The remote deletion used one atomic update with an explicit expected head
for every ref. Corresponding tracking refs are gone. Local branches are now only
`main` and `codex/g027-runtime`; remote branches are only `main` and
`prelaunch-foundation`. Other refs and tags were outside this cleanup.

Dependency [PR 6](https://github.com/wizards-ecosystem/wizards-ink/pull/6) is closed
as superseded by the integrated Salsa migration. Preparation
[PR 10](https://github.com/wizards-ecosystem/wizards-ink/pull/10) remains open and
draft. The repository remains private, and remote main remains at `360f0a11`.
Concurrent branding edits and the owner's `ecosystem_todo.md` were preserved.
The active G-024 compiler work still needs implementation and integration; retiring
the obsolete folders does not complete the Foundation goal or declare a release.

## Final integration of the runtime checkout, 2026-09-06

The active `wizards-ink-g027-runtime` checkout carried the interrupted G-024
compiler-limit change set. It was completed in place, committed as
`98ac661` on top of the branding commit `c9865e1`, fast-forwarded into `main`, and
recorded in [compiler-budgets-2026-09-06.md](../compiler-budgets-2026-09-06.md). The
worktree folder and its local `codex/g027-runtime` branch were then removed with
`git worktree remove` and `git branch -d`; the branch head is reachable from `main`.

Preparation [PR 10](https://github.com/wizards-ecosystem/wizards-ink/pull/10) was
recorded as merged by GitHub when `main` was pushed past its head at `03b06b6`. Git now
registers only the `wizards-ink` main checkout, and the local branch list is only
`main`. The merged `prelaunch-foundation` remote branch was deleted later the same day,
so remote branches are only `main`. The repository remains private.
