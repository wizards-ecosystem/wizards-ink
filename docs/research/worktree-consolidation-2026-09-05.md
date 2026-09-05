# Worktree reconciliation, 2026-09-05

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

The [retained consolidation archive](artifacts/prelaunch-consolidation-7ae3565/README.md)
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
clean main state remains part of the [Foundation scope](foundation-preparation-2026-09-04.md#authorized-scope).
This inventory performs no deletion, baseline declaration or publication.

## Subsequent evidence retention

Checkpoint `dfeb4613b1bfa486b9a3baacd181b81807eb5665` integrated the reviewed editor
and Salsa source and committed the consolidation archive referenced above. Its
[editor-publication record](editor-publication-2026-09-05.md) binds the combined tests.
The table remains the original disposition at `f5da982`.

The [folder-evidence archive](artifacts/prelaunch-folder-retention-2026-09-05/README.md)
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
